use super::*;
use std::ffi::OsString;
use std::process::Command;

#[derive(Deserialize)]
pub(super) struct Probe {
    streams: Vec<Stream>,
    format: Option<Format>,
}

#[derive(Deserialize)]
struct Stream {
    index: u64,
    #[serde(default)]
    codec_type: String,
    codec_name: Option<String>,
    disposition: Option<Disposition>,
}

#[derive(Deserialize)]
struct Disposition {
    attached_pic: Option<u64>,
}

#[derive(Deserialize)]
struct Format {
    duration: Option<String>,
}

impl Probe {
    fn duration(&self) -> Option<u64> {
        let value = self.format.as_ref()?.duration.as_deref()?;
        let (seconds, fraction) = value.split_once('.').unwrap_or((value, ""));
        let fraction = fraction.as_bytes();
        if !fraction.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let ms = fraction
            .iter()
            .take(3)
            .enumerate()
            .map(|(index, digit)| u64::from(digit - b'0') * [100, 10, 1][index])
            .sum::<u64>();
        seconds
            .parse::<u64>()
            .ok()?
            .checked_mul(1000)?
            .checked_add(ms)
    }

    fn video(&self) -> Option<&Stream> {
        self.streams.iter().find(|stream| {
            stream.codec_type == "video"
                && stream
                    .disposition
                    .as_ref()
                    .and_then(|value| value.attached_pic)
                    != Some(1)
        })
    }

    fn audio(&self) -> impl Iterator<Item = &Stream> {
        self.streams
            .iter()
            .filter(|stream| stream.codec_type == "audio")
    }
}

pub(super) fn probe(
    settings: &Settings,
    input: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Probe, Error> {
    let bytes = tool::run(
        "ffprobe",
        Command::new(&settings.ffprobe).args([
            "-v", "error", "-protocol_whitelist", "file,pipe",
            "-show_entries", "stream=index,codec_type,codec_name:stream_disposition=attached_pic:format=duration",
            "-of", "json",
        ]).arg(input),
        ctx,
    )?;
    let probe: Probe =
        serde_json::from_slice(&bytes).map_err(|error| Error::InvalidProbe(error.to_string()))?;
    ctx.progress();
    Ok(probe)
}

pub(super) struct Output {
    pub name: String,
    pub subtitle: Option<PathBuf>,
    add_subtitle_track: bool,
    seek_ms: Option<u64>,
    length_ms: Option<u64>,
    args: Vec<OsString>,
}

impl Output {
    fn new(name: String) -> Result<Self, Error> {
        validate_name(&name)?;
        let extension = Path::new(&name)
            .extension()
            .and_then(|ext| ext.to_str())
            .ok_or_else(|| invalid("output file name must include a format extension"))?
            .to_ascii_lowercase();
        // Playlist and manifest muxers can write additional files.
        if !still_image(&extension)
            && !matches!(
                extension.as_str(),
                "aac"
                    | "ac3"
                    | "aif"
                    | "aiff"
                    | "amr"
                    | "apng"
                    | "asf"
                    | "avi"
                    | "caf"
                    | "dts"
                    | "eac3"
                    | "flac"
                    | "flv"
                    | "gif"
                    | "m2ts"
                    | "m4a"
                    | "m4v"
                    | "mka"
                    | "mkv"
                    | "mov"
                    | "mp2"
                    | "mp3"
                    | "mp4"
                    | "mpeg"
                    | "mpg"
                    | "oga"
                    | "ogg"
                    | "ogv"
                    | "opus"
                    | "srt"
                    | "ts"
                    | "vob"
                    | "wav"
                    | "webm"
                    | "wma"
                    | "wmv"
                    | "wv"
                    | "3gp"
            )
        {
            return Err(invalid(format!("unsupported output format: {extension}")));
        }
        Ok(Self {
            name,
            subtitle: None,
            add_subtitle_track: false,
            seek_ms: None,
            length_ms: None,
            args: Vec::new(),
        })
    }

    fn args(&mut self, args: impl IntoIterator<Item = impl Into<OsString>>) {
        self.args.extend(args.into_iter().map(Into::into));
    }

    fn clip(&mut self, start_ms: u64, end_ms: Option<u64>) {
        self.seek_ms = (start_ms != 0).then_some(start_ms);
        self.length_ms = end_ms.map(|end_ms| end_ms - start_ms);
    }
}

fn still_image(extension: &str) -> bool {
    matches!(
        extension,
        "avif"
            | "bmp"
            | "dpx"
            | "exr"
            | "jpeg"
            | "jpg"
            | "jxl"
            | "pam"
            | "pbm"
            | "pcx"
            | "pgm"
            | "png"
            | "ppm"
            | "qoi"
            | "tga"
            | "tif"
            | "tiff"
            | "webp"
    )
}

fn seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

pub(super) fn plan(
    request: Request,
    probe: &Probe,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(Vec<Output>, Vec<String>), Error> {
    let mut skipped = Vec::new();
    let outputs = match request {
        Request::Convert {
            output, options, ..
        } => vec![conversion(output, options, probe)?],
        Request::Frame { output, .. } => {
            let video = probe
                .video()
                .ok_or_else(|| invalid("the input has no video stream"))?;
            let mut output = Output::new(output)?;
            if !output.name.rsplit_once('.').is_some_and(|(_, ext)| {
                still_image(&ext.to_ascii_lowercase()) || ext.eq_ignore_ascii_case("gif")
            }) {
                return Err(invalid("frame requires an image output format"));
            }
            output.seek_ms = Some(probe.duration().map_or(1000, |ms| (ms / 10).min(1000)));
            output.args([
                "-map".into(),
                format!("0:{}", video.index),
                "-frames:v".into(),
                "1".into(),
            ]);
            vec![output]
        }
        Request::Extract { prefix, .. } => {
            validate_name(&prefix)?;
            let mut outputs = Vec::new();
            for stream in &probe.streams {
                check_stop(ctx)?;
                let (extension, codec) = match stream.codec_type.as_str() {
                    "video"
                        if stream
                            .disposition
                            .as_ref()
                            .and_then(|value| value.attached_pic)
                            != Some(1) =>
                    {
                        ("mkv", "copy")
                    }
                    "audio" => ("mka", "copy"),
                    "subtitle" if text_subtitle(stream.codec_name.as_deref()) => ("srt", "srt"),
                    "subtitle" => {
                        let message = format!(
                            "Skipped subtitle stream {}: cannot convert its codec to SRT",
                            stream.index
                        );
                        ctx.log(Level::Yellow, &message);
                        skipped.push(message);
                        continue;
                    }
                    _ => continue,
                };
                let mut output = Output::new(format!(
                    "{prefix}-{}-{}.{extension}",
                    stream.codec_type, stream.index
                ))?;
                output.args([
                    "-map".into(),
                    format!("0:{}", stream.index),
                    "-c".into(),
                    codec.into(),
                ]);
                if stream.codec_type == "subtitle" {
                    output.args(["-copyts"]);
                }
                outputs.push(output);
                ctx.progress();
            }
            if outputs.is_empty() && skipped.is_empty() {
                return Err(invalid("the input has no video, audio or subtitle streams"));
            }
            outputs
        }
        Request::RemoveRanges { output, ranges, .. } => {
            let output = remove(output, ranges, probe)?;
            for stream in &probe.streams {
                if stream.codec_type == "subtitle"
                    || (stream.codec_type == "video"
                        && probe
                            .video()
                            .is_some_and(|video| video.index != stream.index))
                {
                    let message = format!(
                        "Skipped {} stream {} while removing ranges",
                        stream.codec_type, stream.index
                    );
                    ctx.log(Level::Yellow, &message);
                    skipped.push(message);
                }
            }
            vec![output]
        }
        Request::Split {
            output,
            mut points_ms,
            ..
        } => {
            let output = Output::new(output)?;
            let (stem, extension) = output
                .name
                .rsplit_once('.')
                .ok_or_else(|| invalid("missing format extension"))?;
            let duration = duration(probe)?;
            points_ms.sort_unstable();
            if points_ms.is_empty()
                || points_ms.first() == Some(&0)
                || points_ms.last().is_some_and(|point| *point >= duration)
                || points_ms.windows(2).any(|pair| pair[0] == pair[1])
            {
                return Err(invalid(
                    "split points must be distinct and strictly inside the media duration",
                ));
            }
            let mut start = 0;
            let mut outputs = Vec::new();
            for (index, end) in points_ms.into_iter().chain([duration]).enumerate() {
                check_stop(ctx)?;
                let mut piece = Output::new(format!("{stem}-{}.{extension}", index + 1))?;
                piece.clip(start, Some(end));
                outputs.push(piece);
                start = end;
            }
            outputs
        }
    };
    Ok((outputs, skipped))
}

fn text_subtitle(codec: Option<&str>) -> bool {
    matches!(
        codec,
        Some(
            "subrip"
                | "ass"
                | "ssa"
                | "mov_text"
                | "webvtt"
                | "text"
                | "sami"
                | "microdvd"
                | "mpl2"
                | "jacosub"
                | "pjs"
                | "realtext"
                | "stl"
                | "subviewer"
                | "subviewer1"
                | "vplayer"
                | "ttml"
                | "eia_608"
                | "arib_caption"
        )
    )
}

fn duration(probe: &Probe) -> Result<u64, Error> {
    probe
        .duration()
        .filter(|duration| *duration > 0)
        .ok_or_else(|| invalid("the input has no known positive duration"))
}

fn conversion(name: String, options: ConvertOptions, probe: &Probe) -> Result<Output, Error> {
    let mut output = Output::new(name)?;
    if let Some(clip) = options.clip {
        if clip.start_ms >= clip.end_ms
            || probe
                .duration()
                .is_some_and(|duration| clip.start_ms >= duration)
        {
            return Err(invalid(
                "clip must have an increasing time range that starts inside the input",
            ));
        }
        output.clip(clip.start_ms, Some(clip.end_ms));
    }
    let mut video_filters = Vec::new();
    if let Some(size) = options.size {
        if size.0 == 0
            || size.1 == 0
            || size.0 > i32::MAX as u64
            || size.1 > i32::MAX as u64
            || probe.video().is_none()
        {
            return Err(invalid(
                "resize requires video or an image and positive dimensions in FFmpeg's range",
            ));
        }
        video_filters.push(format!("scale={}:{}", size.0, size.1));
    }
    if let Some(db) = options.volume_db {
        if !db.is_finite() || probe.audio().next().is_none() {
            return Err(invalid(
                "volume change requires audio and a finite dB value",
            ));
        }
        output.args(["-af".into(), format!("volume={db}dB")]);
    }
    if let Some(subtitles) = options.subtitles {
        if probe.video().is_none() {
            return Err(invalid("subtitles require a video stream"));
        }
        match subtitles {
            Subtitles::BurnIn(path) => {
                let source = local_file(&path)?;
                let path = source
                    .to_str()
                    .ok_or_else(|| invalid("subtitle path must be UTF-8 for burn-in"))?;
                // The filter graph and filter options each consume one level of escaping.
                let path = escape(path, "\\':");
                let filter = format!("subtitles=filename={}", escape(&path, "\\'[],;"));
                if let Some(seek) = output.seek_ms {
                    video_filters.push(format!("setpts=PTS+{}/TB", seconds(seek)));
                    video_filters.push(filter);
                    video_filters.push(format!("setpts=PTS-{}/TB", seconds(seek)));
                } else {
                    video_filters.push(filter);
                }
                output.subtitle = Some(source);
            }
            Subtitles::Track(path) => {
                output.subtitle = Some(local_file(&path)?);
                output.add_subtitle_track = true;
                let codec = match output
                    .name
                    .rsplit_once('.')
                    .map(|(_, ext)| ext.to_ascii_lowercase())
                    .as_deref()
                {
                    Some("mp4" | "mov" | "m4v") => "mov_text",
                    Some("webm") => "webvtt",
                    _ => "srt",
                };
                output.args([
                    "-map", "0:v", "-map", "0:a?", "-map", "0:s?", "-map", "1:s:0", "-c:s", codec,
                ]);
            }
        }
    }
    if options.drop_metadata {
        output.args([
            "-map_metadata",
            "-1",
            "-map_metadata:s",
            "-1",
            "-map_chapters",
            "-1",
            "-fflags",
            "+bitexact",
            "-flags",
            "+bitexact",
        ]);
        if probe.video().is_some() {
            video_filters.push("sidedata=mode=delete".into());
        }
    }
    if !video_filters.is_empty() {
        output.args(["-vf".into(), video_filters.join(",")]);
    }
    Ok(output)
}

fn escape(text: &str, special: &str) -> String {
    let mut escaped = String::new();
    for character in text.chars() {
        if special.contains(character) || character.is_whitespace() {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn remove(name: String, mut ranges: Vec<TimeRange>, probe: &Probe) -> Result<Output, Error> {
    let mut output = Output::new(name)?;
    let duration = duration(probe)?;
    if ranges.is_empty()
        || ranges
            .iter()
            .any(|range| range.start_ms >= range.end_ms || range.end_ms > duration)
    {
        return Err(invalid(
            "removal needs increasing time ranges inside the media duration",
        ));
    }
    ranges.sort_by_key(|range| range.start_ms);
    let mut kept = Vec::new();
    let mut start = 0;
    for range in ranges {
        if range.start_ms > start {
            kept.push((start, range.start_ms));
        }
        start = start.max(range.end_ms);
    }
    if start < duration {
        kept.push((start, duration));
    }
    if kept.is_empty() {
        return Err(invalid("removal would leave no media"));
    }

    let video = probe.video();
    let audio: Vec<_> = probe.audio().collect();
    if video.is_none() && audio.is_empty() {
        return Err(invalid("the input has no video or audio"));
    }
    let mut graph = String::new();
    let mut inputs = String::new();
    for (index, (start, end)) in kept.iter().enumerate() {
        let start = seconds(*start);
        let end = seconds(*end);
        if let Some(video) = video {
            graph.push_str(&format!(
                "[0:{}]trim=start={start}:end={end},setpts=PTS-STARTPTS[v{index}];",
                video.index
            ));
            inputs.push_str(&format!("[v{index}]"));
        }
        for (track, audio) in audio.iter().enumerate() {
            graph.push_str(&format!(
                "[0:{}]atrim=start={start}:end={end},asetpts=PTS-STARTPTS[a{index}_{track}];",
                audio.index
            ));
            inputs.push_str(&format!("[a{index}_{track}]"));
        }
    }
    graph.push_str(&format!(
        "{inputs}concat=n={}:v={}:a={}",
        kept.len(),
        u8::from(video.is_some()),
        audio.len()
    ));
    let mut labels = Vec::new();
    if video.is_some() {
        labels.push("[video]".into());
    }
    labels.extend((0..audio.len()).map(|track| format!("[audio{track}]")));
    graph.push_str(&labels.concat());
    output.args(["-filter_complex".into(), graph]);
    for label in labels {
        output.args(["-map".into(), label]);
    }
    Ok(output)
}

pub(super) fn convert(
    settings: &Settings,
    input: &Path,
    output: &Output,
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let mut command = Command::new(&settings.ffmpeg);
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-nostats",
        "-progress",
        "pipe:2",
        "-y",
    ]);
    if let Some(seek) = output.seek_ms {
        command.arg("-ss").arg(seconds(seek));
    }
    command
        .args(["-protocol_whitelist", "file,pipe", "-i"])
        .arg(input);
    if let Some(extra) = output
        .subtitle
        .as_ref()
        .filter(|_| output.add_subtitle_track)
    {
        if let Some(seek) = output.seek_ms {
            command.arg("-ss").arg(seconds(seek));
        }
        command
            .args(["-protocol_whitelist", "file,pipe", "-i"])
            .arg(extra);
    }
    if let Some(length) = output.length_ms {
        command.arg("-t").arg(seconds(length));
    }
    command.args(&output.args).arg(path);
    tool::run("ffmpeg", &mut command, ctx)?;
    Ok(())
}
