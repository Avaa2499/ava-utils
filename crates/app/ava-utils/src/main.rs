//! The ava-utils program (`au`): the visitor that sends a job to a crate, and the hidden
//! `__serve <crate>` that runs a crate as its own process.

mod args;
mod attachment_saver_adapter;
mod audio_control_adapter;
mod barcode_reader_adapter;
mod bluetooth_adapter;
mod bulk_renamer_adapter;
mod calendar_adapter;
mod camera_capture_adapter;
mod clipboard_adapter;
mod clock_adapter;
mod compression_adapter;
mod contacts_adapter;
mod crash_reporter_adapter;
mod crashtest_adapter;
mod disk_usage_adapter;
mod document_converter_adapter;
mod downloader_adapter;
mod drive_health_reader_adapter;
mod duplicate_finder_adapter;
mod encrypter_adapter;
mod file_finder_adapter;
mod file_mover_adapter;
mod file_watcher_adapter;
mod firmware_lister_adapter;
mod git_reader_adapter;
mod hasher_adapter;
mod invoice_reader_adapter;
mod keyword_extractor_adapter;
mod log_reader_adapter;
mod loudness_meter_adapter;
mod mail_parser_adapter;
mod media_converter_adapter;
mod metadata_probe_adapter;
mod network_sensor_adapter;
mod notes_adapter;
mod ocr_adapter;
mod package_lister_adapter;
mod playback_log_adapter;
mod player_adapter;
mod process_lister_adapter;
mod process_watchdog_adapter;
mod recent_files_adapter;
mod scene_splitter_adapter;
mod secret_finder_adapter;
mod syncer_adapter;
mod system_sensor_adapter;
mod text_extractor_adapter;
mod todo_list_adapter;
mod trash_lister_adapter;
mod update_checker_adapter;
mod usb_watcher_adapter;
mod visitor;
mod weather_fetcher_adapter;
mod web_searcher_adapter;

use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use au_core::CrateAdapter;
use au_core::locks::install_dir;
use au_core::serve::{Reply, serve};
use visitor::{Outcome, PrepareError};

static ATTACHMENT_SAVER: attachment_saver_adapter::AttachmentSaver =
    attachment_saver_adapter::AttachmentSaver;
static AUDIO_CONTROL: audio_control_adapter::AudioControl = audio_control_adapter::AudioControl;
static BARCODE_READER: barcode_reader_adapter::BarcodeReader =
    barcode_reader_adapter::BarcodeReader;
static BLUETOOTH: bluetooth_adapter::Bluetooth = bluetooth_adapter::Bluetooth;
static BULK_RENAMER: bulk_renamer_adapter::BulkRenamer = bulk_renamer_adapter::BulkRenamer;
static CALENDAR: calendar_adapter::Calendar = calendar_adapter::Calendar;
static CAMERA_CAPTURE: camera_capture_adapter::CameraCapture =
    camera_capture_adapter::CameraCapture;
static COMPRESSION: compression_adapter::Compression = compression_adapter::Compression;
static CONTACTS: contacts_adapter::Contacts = contacts_adapter::Contacts;
static CRASH_REPORTER: crash_reporter_adapter::CrashReporter =
    crash_reporter_adapter::CrashReporter;
static DISK_USAGE: disk_usage_adapter::DiskUsage = disk_usage_adapter::DiskUsage;
static DOCUMENT_CONVERTER: document_converter_adapter::DocumentConverter =
    document_converter_adapter::DocumentConverter;
static DUPLICATE_FINDER: duplicate_finder_adapter::DuplicateFinder =
    duplicate_finder_adapter::DuplicateFinder;
static ENCRYPTER: encrypter_adapter::Encrypter = encrypter_adapter::Encrypter;
static FILE_FINDER: file_finder_adapter::FileFinder = file_finder_adapter::FileFinder;
static FILE_MOVER: file_mover_adapter::FileMover = file_mover_adapter::FileMover;
static GIT_READER: git_reader_adapter::GitReader = git_reader_adapter::GitReader;
static HASHER: hasher_adapter::Hasher = hasher_adapter::Hasher;
static INVOICE_READER: invoice_reader_adapter::InvoiceReader =
    invoice_reader_adapter::InvoiceReader;
static KEYWORD_EXTRACTOR: keyword_extractor_adapter::KeywordExtractor =
    keyword_extractor_adapter::KeywordExtractor;
static LOUDNESS_METER: loudness_meter_adapter::LoudnessMeter =
    loudness_meter_adapter::LoudnessMeter;
static MEDIA_CONVERTER: media_converter_adapter::MediaConverter =
    media_converter_adapter::MediaConverter;
static METADATA_PROBE: metadata_probe_adapter::MetadataProbe =
    metadata_probe_adapter::MetadataProbe;
static SYSTEM_SENSOR: system_sensor_adapter::SystemSensor = system_sensor_adapter::SystemSensor;
static PROCESS_LISTER: process_lister_adapter::ProcessLister =
    process_lister_adapter::ProcessLister;
static PROCESS_WATCHDOG: process_watchdog_adapter::ProcessWatchdog =
    process_watchdog_adapter::ProcessWatchdog;
static PACKAGE_LISTER: package_lister_adapter::PackageLister =
    package_lister_adapter::PackageLister;
static LOG_READER: log_reader_adapter::LogReader = log_reader_adapter::LogReader;
static FIRMWARE_LISTER: firmware_lister_adapter::FirmwareLister =
    firmware_lister_adapter::FirmwareLister;
static DRIVE_HEALTH_READER: drive_health_reader_adapter::DriveHealthReader =
    drive_health_reader_adapter::DriveHealthReader;
static CLOCK: clock_adapter::Clock = clock_adapter::Clock;
static FILE_WATCHER: file_watcher_adapter::FileWatcher = file_watcher_adapter::FileWatcher;
static USB_WATCHER: usb_watcher_adapter::UsbWatcher = usb_watcher_adapter::UsbWatcher;
static CLIPBOARD: clipboard_adapter::Clipboard = clipboard_adapter::Clipboard;
static DOWNLOADER: downloader_adapter::Downloader = downloader_adapter::Downloader;
static WEATHER_FETCHER: weather_fetcher_adapter::WeatherFetcher =
    weather_fetcher_adapter::WeatherFetcher;
static WEB_SEARCHER: web_searcher_adapter::WebSearcher = web_searcher_adapter::WebSearcher;
static NETWORK_SENSOR: network_sensor_adapter::NetworkSensor =
    network_sensor_adapter::NetworkSensor;
static MAIL_PARSER: mail_parser_adapter::MailParser = mail_parser_adapter::MailParser;
static NOTES: notes_adapter::Notes = notes_adapter::Notes;
static OCR: ocr_adapter::Ocr = ocr_adapter::Ocr;
static PLAYBACK_LOG: playback_log_adapter::PlaybackLog = playback_log_adapter::PlaybackLog;
static PLAYER: player_adapter::Player = player_adapter::Player;
static SCENE_SPLITTER: scene_splitter_adapter::SceneSplitter =
    scene_splitter_adapter::SceneSplitter;
static SECRET_FINDER: secret_finder_adapter::SecretFinder = secret_finder_adapter::SecretFinder;
static SYNCER: syncer_adapter::Syncer = syncer_adapter::Syncer;
static TRASH_LISTER: trash_lister_adapter::TrashLister = trash_lister_adapter::TrashLister;
static RECENT_FILES: recent_files_adapter::RecentFiles = recent_files_adapter::RecentFiles;
static TODO_LIST: todo_list_adapter::TodoList = todo_list_adapter::TodoList;
static TEXT_EXTRACTOR: text_extractor_adapter::TextExtractor =
    text_extractor_adapter::TextExtractor;

const CRATES: &[&dyn CrateAdapter] = &[
    &ATTACHMENT_SAVER,
    &AUDIO_CONTROL,
    &BARCODE_READER,
    &BLUETOOTH,
    &BULK_RENAMER,
    &CALENDAR,
    &CAMERA_CAPTURE,
    &COMPRESSION,
    &CONTACTS,
    &CRASH_REPORTER,
    &DISK_USAGE,
    &DOCUMENT_CONVERTER,
    &DUPLICATE_FINDER,
    &ENCRYPTER,
    &FILE_FINDER,
    &FILE_MOVER,
    &GIT_READER,
    &HASHER,
    &INVOICE_READER,
    &KEYWORD_EXTRACTOR,
    &LOUDNESS_METER,
    &MEDIA_CONVERTER,
    &METADATA_PROBE,
    &NOTES,
    &OCR,
    &PLAYBACK_LOG,
    &PLAYER,
    &NETWORK_SENSOR,
    &WEB_SEARCHER,
    &WEATHER_FETCHER,
    &DOWNLOADER,
    &CLIPBOARD,
    &DRIVE_HEALTH_READER,
    &FIRMWARE_LISTER,
    &LOG_READER,
    &MAIL_PARSER,
    &PACKAGE_LISTER,
    &PROCESS_LISTER,
    &PROCESS_WATCHDOG,
    &SYSTEM_SENSOR,
    &RECENT_FILES,
    &SCENE_SPLITTER,
    &SECRET_FINDER,
    &SYNCER,
    &TEXT_EXTRACTOR,
    &TODO_LIST,
    &TRASH_LISTER,
    &UPDATE_CHECKER,
    &CLOCK,
    &FILE_WATCHER,
    &USB_WATCHER,
];

static UPDATE_CHECKER: update_checker_adapter::UpdateChecker =
    update_checker_adapter::UpdateChecker;

static CRASH_TEST: crashtest_adapter::CrashTest = crashtest_adapter::CrashTest;

fn find(name: &str) -> Option<&'static dyn CrateAdapter> {
    if name == CRASH_TEST.name() {
        return Some(&CRASH_TEST);
    }
    CRATES.iter().copied().find(|c| c.name() == name)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [hidden, name] if hidden == "__serve" => run_serve(name),
        [command] if command == "gui" => run_gui(),
        [name, rest @ ..] => visit(name, rest),
        [] => {
            eprintln!("usage: ava-utils <crate> <command> [arguments...]");
            eprintln!("crates: {}", names());
            ExitCode::from(2)
        }
    }
}

fn names() -> String {
    CRATES
        .iter()
        .map(|c| c.name())
        .collect::<Vec<_>>()
        .join(", ")
}

struct GuiBackend {
    install: std::path::PathBuf,
}

impl gui::Backend for GuiBackend {
    fn manifests(&self) -> Vec<&'static str> {
        CRATES.iter().map(|c| c.manifest()).collect()
    }

    fn status(&self, name: &str) -> Result<au_core::locks::Status, String> {
        au_core::locks::status(&au_core::locks::CratePaths::new(&self.install, name)?)
    }

    fn start(&self, name: &str) -> Result<(), String> {
        let adapter = find(name).ok_or_else(|| format!("unknown crate {name:?}"))?;
        visitor::start(&self.install, adapter)
    }

    fn check(&self, name: &str, line: &[String]) -> Result<(), String> {
        gui_job(name, line).map(|_| ())
    }

    fn run(
        &self,
        name: &str,
        line: &[String],
        stop: &std::sync::atomic::AtomicBool,
        on_line: &mut dyn FnMut(String),
    ) -> Result<String, String> {
        let job = gui_job(name, line)?;
        let on_line = std::cell::RefCell::new(on_line);
        let outcome = visitor::run(
            &self.install,
            "gui",
            &job,
            stop,
            // The window asked for the yes before calling this.
            &mut |_| true,
            &mut |result| (on_line.borrow_mut())(result.to_string()),
            &mut |warning| (on_line.borrow_mut())(warning.to_string()),
        );
        match outcome? {
            Outcome::Replied(Reply::Ok(value)) => {
                Ok(serde_json::to_string_pretty(&value).expect("json"))
            }
            Outcome::Replied(Reply::Error(message)) => Err(message),
            Outcome::NotApproved => Err("not sent".into()),
        }
    }

    fn install_dir(&self) -> std::path::PathBuf {
        self.install.clone()
    }
}

fn gui_job(name: &str, line: &[String]) -> Result<visitor::Job, String> {
    visitor::prepare(find(name), line).map_err(|error| match error {
        PrepareError::UnknownCrate => format!("unknown crate {name:?}"),
        PrepareError::BadArguments { error, help } => format!("{error}\n{help}"),
    })
}

fn run_gui() -> ExitCode {
    let result = install_dir()
        .map_err(|e| e.to_string())
        .and_then(|install| gui::run(std::sync::Arc::new(GuiBackend { install })));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gui: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_serve(name: &str) -> ExitCode {
    let Some(adapter) = find(name) else {
        eprintln!("unknown crate {name:?}");
        return ExitCode::from(2);
    };
    let result = install_dir()
        .map_err(|e| e.to_string())
        .and_then(|install| serve(adapter, &install));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{name}: {error}");
            ExitCode::FAILURE
        }
    }
}

fn visit(name: &str, rest: &[String]) -> ExitCode {
    let job = match visitor::prepare(find(name), rest) {
        Ok(job) => job,
        Err(PrepareError::UnknownCrate) => {
            eprintln!("unknown crate {name:?}; crates: {}", names());
            return ExitCode::from(2);
        }
        Err(PrepareError::BadArguments { error, help }) => {
            eprintln!("{error}");
            eprintln!("{help}");
            return ExitCode::from(2);
        }
    };

    if name == "file-mover" && job.command == "delete" && !io::stdin().is_terminal() {
        eprintln!("file-mover delete requires approval at a terminal");
        return ExitCode::FAILURE;
    }

    let install = match install_dir() {
        Ok(install) => install,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let outcome = visitor::run(
        &install,
        "au",
        &job,
        &std::sync::atomic::AtomicBool::new(false),
        &mut |job| {
            println!("crate:     {name}");
            println!("command:   {}", job.command);
            println!("arguments: {:?}", job.arguments);
            print!("Run? [y/N] ");
            let _ = io::stdout().flush();
            let mut answer = String::new();
            let _ = io::stdin().read_line(&mut answer);
            matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
        },
        &mut |result| println!("{result}"),
        &mut |warning| eprintln!("{warning}"),
    );
    match outcome {
        Ok(Outcome::NotApproved) => {
            println!("Not sent.");
            ExitCode::from(1)
        }
        Ok(Outcome::Replied(Reply::Ok(value))) => {
            println!("{}", serde_json::to_string_pretty(&value).expect("json"));
            ExitCode::SUCCESS
        }
        Ok(Outcome::Replied(Reply::Error(message))) => {
            eprintln!("{name}: {message}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
