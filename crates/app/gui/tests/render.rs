//! Draws the window offscreen with the software renderer and a fake backend.
//! Set `AU_GUI_SHOT=/path/to.png` to also save the picture.

use std::rc::Rc;
use std::sync::Arc;

use au_core::locks::Status;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

struct Fake;

impl gui::Backend for Fake {
    fn manifests(&self) -> Vec<&'static str> {
        vec![
            "name = \"notes\"\ndescription = \"text you write → stored notes\"\ntakes = [\"text\"]\ngives = [\"stored notes\"]\n[[commands]]\nname = \"create\"\nhelp = \"Save a new note: create <title> <body>\"\n",
            "name = \"downloader\"\ndescription = \"url → file\"\ntakes = [\"url\"]\ngives = [\"file\"]\n",
            "name = \"clock\"\ndescription = \"schedules → ticks\"\nlistener = true\n",
        ]
    }

    fn status(&self, name: &str) -> Result<Status, String> {
        Ok(match name {
            "notes" => Status::Running,
            "clock" => Status::Starting,
            _ => Status::Stopped,
        })
    }

    fn start(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }

    fn check(&self, _name: &str, _line: &[String]) -> Result<(), String> {
        Ok(())
    }

    fn run(
        &self,
        _name: &str,
        _line: &[String],
        _stop: &std::sync::atomic::AtomicBool,
        _on_line: &mut dyn FnMut(String),
    ) -> Result<String, String> {
        Err("not in this test".into())
    }

    fn config_path(&self) -> std::path::PathBuf {
        std::env::temp_dir()
            .join(format!("au-gui-render-{}", std::process::id()))
            .join("config.toml")
    }
}

#[test]
fn window_draws_offscreen() {
    let (w, h) = (1320u32, 820u32);
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    window.set_size(slint::PhysicalSize::new(w, h));
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();

    let ui = gui::build(Arc::new(Fake)).unwrap();
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();
    let mut buffer = vec![slint::Rgb8Pixel::default(); (w * h) as usize];
    assert!(window.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, w as usize);
    }));
    let first = buffer[0];
    assert!(
        buffer.iter().any(|p| *p != first),
        "the window drew nothing"
    );

    if let Some(path) = std::env::var_os("AU_GUI_SHOT") {
        let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut encoder = png::Encoder::new(file, w, h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let bytes: Vec<u8> = buffer.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&bytes)
            .unwrap();
    }
}
