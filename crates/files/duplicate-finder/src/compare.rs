use super::*;
use std::io::{BufReader, Read};

const WIDTH: u32 = 8;
const HEIGHT: u32 = 8;

pub(super) fn exact(
    candidates: Vec<Candidate>,
    scratch: &Path,
    response: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<Vec<PathBuf>>, Error> {
    let mut sizes = BTreeMap::<_, Vec<_>>::new();
    for candidate in candidates {
        check_stop(ctx)?;
        sizes
            .entry(candidate.metadata.len())
            .or_default()
            .push(candidate);
    }
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (size, candidates) in sizes.into_iter().filter(|(_, files)| files.len() > 1) {
        for candidate in candidates {
            check_stop(ctx)?;
            let hash_dir = tempfile::tempdir_in(scratch)?;
            let mut sub = SubCtx {
                ctx,
                scratch: hash_dir.path(),
                tools: None,
            };
            let result = hasher::run(
                hasher::Request::Hash {
                    path: candidate.path.clone(),
                    algorithm: Some(hasher::Algorithm::Blake3),
                },
                &mut sub,
            );
            hash_dir.close()?;
            check_stop(ctx)?;
            ctx.progress();
            match result {
                Ok(hasher::Response::Hash { digest, .. }) => match candidate.unchanged() {
                    Ok(()) => groups
                        .entry((size, digest))
                        .or_default()
                        .push(candidate.path),
                    Err(error) => skip(candidate.path, error, response, ctx),
                },
                Ok(_) => skip(candidate.path, "unexpected hash response", response, ctx),
                Err(error) => skip(candidate.path, error, response, ctx),
            }
        }
    }
    Ok(groups
        .into_values()
        .filter(|group| group.len() > 1)
        .collect())
}

pub(super) fn look_alike(
    candidates: Vec<Candidate>,
    scratch: &Path,
    settings: &Settings,
    response: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<Vec<PathBuf>>, Error> {
    let mut groups: Vec<Vec<(PathBuf, Vec<u8>)>> = Vec::new();
    for candidate in candidates {
        check_stop(ctx)?;
        let fingerprint = preview(&candidate, scratch, settings, ctx);
        check_stop(ctx)?;
        ctx.progress();
        let pixels = match fingerprint {
            Ok(pixels) => pixels,
            Err(error) => {
                skip(candidate.path, error, response, ctx);
                continue;
            }
        };

        // Require every pair to meet the threshold. A sequence of near matches
        // cannot join two pictures that are too different from each other.
        let mut matching = None;
        for group in &mut groups {
            let mut fits = true;
            for (_, other) in group.iter() {
                check_stop(ctx)?;
                ctx.progress();
                if !similar(&pixels, other, settings.similarity) {
                    fits = false;
                    break;
                }
            }
            if fits {
                matching = Some(group);
                break;
            }
        }
        let member = (candidate.path, pixels);
        if let Some(group) = matching {
            group.push(member);
        } else {
            groups.push(vec![member]);
        }
    }
    Ok(groups
        .into_iter()
        .filter(|group| group.len() > 1)
        .map(|group| group.into_iter().map(|(path, _)| path).collect())
        .collect())
}

fn similar(a: &[u8], b: &[u8], threshold: u64) -> bool {
    let difference: u64 = a
        .iter()
        .zip(b)
        .map(|(&a, &b)| u64::from(a.abs_diff(b)))
        .sum();
    let max = u64::from(WIDTH * HEIGHT * 3) * 255;
    difference * 100 <= (100 - threshold) * max
}

fn preview(
    candidate: &Candidate,
    scratch: &Path,
    settings: &Settings,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    candidate.unchanged()?;
    let mut header = Vec::new();
    File::open(&candidate.path)?
        .take(32)
        .read_to_end(&mut header)?;
    image::guess_format(&header)?;

    // Each conversion has a fresh data folder. Its output and completion
    // record are private to this preview and disappear with it.
    let preview_dir = tempfile::tempdir_in(scratch)?;
    let mut sub = SubCtx {
        ctx,
        scratch: preview_dir.path(),
        tools: Some(settings),
    };
    let result = media_converter::run(
        media_converter::Request::Convert {
            input: candidate.path.clone(),
            output: "preview.ppm".into(),
            options: media_converter::ConvertOptions {
                size: Some((u64::from(WIDTH), u64::from(HEIGHT))),
                ..Default::default()
            },
        },
        &mut sub,
    )?;
    let [path] = result.files.as_slice() else {
        return Err(io::Error::other("expected one image preview").into());
    };
    let mut reader = image::ImageReader::with_format(
        BufReader::new(File::open(path)?.take(4096)),
        image::ImageFormat::Pnm,
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(WIDTH);
    limits.max_image_height = Some(HEIGHT);
    reader.limits(limits);
    let preview = reader.decode()?;
    if preview.width() != WIDTH || preview.height() != HEIGHT {
        return Err(io::Error::other("unexpected preview dimensions").into());
    }
    candidate.unchanged()?;
    preview_dir.close()?;
    Ok(preview.into_rgb8().into_raw())
}

struct SubCtx<'a> {
    ctx: &'a mut dyn Ctx<Response>,
    scratch: &'a Path,
    tools: Option<&'a Settings>,
}

impl<R> Ctx<R> for SubCtx<'_> {
    fn progress(&mut self) {
        self.ctx.progress();
    }

    fn setting(&self, name: &str) -> Option<String> {
        let tools = self.tools?;
        match name {
            "ffmpeg" => Some(tools.ffmpeg.clone()),
            "ffprobe" => Some(tools.ffprobe.clone()),
            _ => None,
        }
    }

    fn log(&mut self, level: Level, message: &str) {
        self.ctx.log(level, message);
    }

    fn data_dir(&self) -> &Path {
        self.scratch
    }

    fn emit(&mut self, _result: R) {}

    fn job_id(&self) -> &str {
        "preview"
    }

    fn stopping(&self) -> bool {
        self.ctx.stopping()
    }
}
