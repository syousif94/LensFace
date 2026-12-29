//! LensFlash: writes released firmware to an M5Stack StopWatch over USB.

#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod flash;
mod image;
mod releases;

use flash::{Port, Step};
use gpui::{
    div, prelude::*, px, rgb, size, App, Bounds, Context, Div, PathPromptOptions, SharedString, Stateful, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
};
use releases::Release;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const BACKGROUND: u32 = 0x16171b;
const PANEL: u32 = 0x202227;
const LINE: u32 = 0x33363d;
const TEXT: u32 = 0xe9eaee;
const DIM: u32 = 0x9a9ea8;
const ACCENT: u32 = 0x4c8dff;
const DANGER: u32 = 0xe5534b;
const GOOD: u32 = 0x4cc38a;

/// What gets written: a release, or a file the person chose.
#[derive(Clone, PartialEq)]
enum Source {
    Release(Release),
    File(PathBuf),
}

enum Releases {
    Loading,
    Listed(Vec<Release>),
    Failed(String),
}

enum Job {
    Idle,
    Confirming,
    Downloading,
    Flashing(Step),
    Done(String),
    Failed(String),
}

struct Flasher {
    ports: Vec<Port>,
    port: Option<String>,
    releases: Releases,
    source: Option<Source>,
    erase_settings: bool,
    job: Job,
}

impl Flasher {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self { ports: Vec::new(), port: None, releases: Releases::Loading, source: None, erase_settings: false, job: Job::Idle };
        this.set_ports(flash::ports());
        this.load_releases(cx);
        // Watch for a face being plugged in or pulled out.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let ports = cx.background_spawn(async { flash::ports() }).await;
            let alive = this.update(cx, |this, cx| {
                if !this.busy() && ports != this.ports {
                    this.set_ports(ports);
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
        this
    }

    fn set_ports(&mut self, ports: Vec<Port>) {
        let still_there = self.port.as_ref().is_some_and(|name| ports.iter().any(|p| &p.name == name));
        if !still_there {
            // Only a port that looks like a face is picked without being asked.
            self.port = ports.iter().find(|p| p.likely).map(|p| p.name.clone());
        }
        self.ports = ports;
    }

    fn load_releases(&mut self, cx: &mut Context<Self>) {
        self.releases = Releases::Loading;
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async { releases::fetch() }).await;
            let _ = this.update(cx, |this, cx| {
                this.releases = match found {
                    Ok(list) => {
                        if this.source.is_none() {
                            this.source = list.first().cloned().map(Source::Release);
                        }
                        Releases::Listed(list)
                    }
                    Err(e) => Releases::Failed(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn busy(&self) -> bool {
        matches!(self.job, Job::Downloading | Job::Flashing(_))
    }

    fn ready(&self) -> bool {
        !self.busy() && self.port.is_some() && self.source.is_some()
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choose".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| {
                        this.source = Some(Source::File(path));
                        this.job = Job::Idle;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let (Some(port), Some(source)) = (self.port.clone(), self.source.clone()) else { return };
        let erase_settings = self.erase_settings;
        let downloading = matches!(&source, Source::Release(r) if !releases::is_downloaded(r));
        self.job = if downloading { Job::Downloading } else { Job::Flashing(Step::Connecting) };
        let step = Arc::new(Mutex::new(None::<Step>));
        let told = step.clone();
        let work = cx.background_spawn(async move {
            let (image, version) = match &source {
                Source::Release(release) => (releases::image(release)?, Some(release.version.clone())),
                Source::File(path) => (std::fs::read(path).map_err(|e| anyhow::anyhow!("Could not read {}: {e}", path.display()))?, None),
            };
            flash::flash(&port, &image, erase_settings, &mut |s| *told.lock().unwrap() = Some(s))?;
            Ok::<_, anyhow::Error>(version)
        });
        // Show the worker's progress while it runs.
        let watched = step.clone();
        let watch = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(80)).await;
            let now = *watched.lock().unwrap();
            let alive = this.update(cx, |this, cx| {
                if let (Some(now), true) = (now, this.busy()) {
                    this.job = Job::Flashing(now);
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            drop(watch);
            let _ = this.update(cx, |this, cx| {
                this.job = match result {
                    Ok(Some(version)) => Job::Done(format!("Firmware {version} is on the face. It is restarting.")),
                    Ok(None) => Job::Done("The firmware is on the face. It is restarting.".into()),
                    Err(e) => Job::Failed(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

fn heading(text: &'static str) -> Div {
    div().text_size(px(12.)).text_color(rgb(DIM)).child(text)
}

fn panel() -> Div {
    div().flex().flex_col().bg(rgb(PANEL)).border_1().border_color(rgb(LINE)).rounded(px(8.)).overflow_hidden()
}

/// One selectable line of a list.
fn row(id: impl Into<SharedString>, title: String, detail: Option<String>, selected: bool, enabled: bool) -> Stateful<Div> {
    let dot = div().size(px(14.)).flex_none().rounded_full().border_1().border_color(rgb(if selected { ACCENT } else { DIM })).when(selected, |d| d.bg(rgb(ACCENT)));
    div()
        .id(id.into())
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(LINE))))
        .child(dot)
        .child(div().flex_1().overflow_hidden().child(title))
        .children(detail.map(|d| div().flex_none().text_size(px(12.)).text_color(rgb(DIM)).child(d)))
}

fn button(id: &'static str, label: impl Into<SharedString>, color: u32, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_4()
        .py_2()
        .rounded(px(8.))
        .flex()
        .justify_center()
        .text_color(rgb(0xffffff))
        .bg(rgb(color))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
        .when(!enabled, |d| d.opacity(0.4))
        .child(label.into())
}

fn megabytes(bytes: usize) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

impl Render for Flasher {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = !self.busy();

        let mut ports = panel();
        if self.ports.is_empty() {
            ports = ports.child(div().px_3().py_2().text_color(rgb(DIM)).child("No face found. Plug it in with a USB-C data cable."));
        }
        for port in &self.ports {
            let name = port.name.clone();
            let selected = self.port.as_ref() == Some(&port.name);
            let detail = (!port.likely).then(|| "may not be a face".to_string());
            ports = ports.child(row(format!("port-{name}"), port.label.clone(), detail, selected, idle).on_click(cx.listener(move |this, _, _, cx| {
                if !this.busy() {
                    this.port = Some(name.clone());
                    this.job = Job::Idle;
                    cx.notify();
                }
            })));
        }

        let mut firmware = panel();
        match &self.releases {
            Releases::Loading => firmware = firmware.child(div().px_3().py_2().text_color(rgb(DIM)).child("Looking for releases…")),
            Releases::Failed(why) => firmware = firmware.child(div().px_3().py_2().text_color(rgb(DIM)).child(why.clone())),
            Releases::Listed(list) if list.is_empty() => {
                firmware = firmware.child(div().px_3().py_2().text_color(rgb(DIM)).child("No firmware has been released yet."))
            }
            Releases::Listed(list) => {
                for (i, release) in list.iter().take(5).enumerate() {
                    let source = Source::Release(release.clone());
                    let selected = self.source.as_ref() == Some(&source);
                    let title = if i == 0 { format!("{} (latest)", release.version) } else { release.version.clone() };
                    let detail = match &release.published {
                        Some(day) => format!("{day} · {}", megabytes(release.size)),
                        None => megabytes(release.size),
                    };
                    firmware = firmware.child(row(format!("release-{}", release.version), title, Some(detail), selected, idle).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if !this.busy() {
                                this.source = Some(source.clone());
                                this.job = Job::Idle;
                                cx.notify();
                            }
                        },
                    )));
                }
            }
        }
        if let Some(Source::File(path)) = &self.source {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            firmware = firmware.child(row("file", name, Some("your file".into()), true, false));
        }

        let erase = self.erase_settings;
        let check = div()
            .id("erase-settings")
            .flex()
            .items_center()
            .gap_3()
            .when(idle, |d| d.cursor_pointer())
            .child(div().size(px(16.)).flex_none().rounded(px(4.)).border_1().border_color(rgb(if erase { ACCENT } else { DIM })).when(erase, |d| d.bg(rgb(ACCENT))))
            .child("Also erase saved settings (Wi-Fi, API key, face)")
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.busy() {
                    this.erase_settings = !this.erase_settings;
                    cx.notify();
                }
            }));

        let action = match &self.job {
            Job::Confirming => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_color(rgb(TEXT)).child(if erase {
                    "This replaces the firmware and erases the face's settings. Keep it plugged in until it restarts."
                } else {
                    "This replaces the firmware on the face. Keep it plugged in until it restarts."
                }))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().child(button("cancel", "Cancel", LINE, true).on_click(cx.listener(|this, _, _, cx| {
                            this.job = Job::Idle;
                            cx.notify();
                        }))))
                        .child(div().flex_1().child(button("confirm", "Write Firmware", if erase { DANGER } else { ACCENT }, true).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.start(cx);
                                cx.notify();
                            },
                        )))),
                ),
            Job::Downloading | Job::Flashing(_) => {
                let (label, part) = match &self.job {
                    Job::Downloading => ("Downloading the firmware…".to_string(), 0.0),
                    Job::Flashing(Step::Connecting) => ("Connecting to the face…".to_string(), 0.0),
                    Job::Flashing(Step::Writing(part)) => (format!("Writing… {:.0}%", part * 100.0), *part),
                    _ => ("Restarting the face…".to_string(), 1.0),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(label)
                    .child(div().h(px(8.)).w_full().rounded_full().bg(rgb(LINE)).child(div().h_full().rounded_full().bg(rgb(ACCENT)).w(gpui::relative(part.clamp(0.0, 1.0)))))
                    .child(div().text_size(px(12.)).text_color(rgb(DIM)).child("Keep the face plugged in."))
            }
            _ => {
                let ready = self.ready();
                let note = match &self.job {
                    Job::Done(text) => Some((text.clone(), GOOD)),
                    Job::Failed(text) => Some((text.clone(), DANGER)),
                    _ => None,
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(note.map(|(text, color)| div().text_color(rgb(color)).child(text)))
                    .child(button("flash", "Flash Firmware", ACCENT, ready).on_click(cx.listener(|this, _, _, cx| {
                        if this.ready() {
                            this.job = Job::Confirming;
                            cx.notify();
                        }
                    })))
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_size(px(20.)).font_weight(gpui::FontWeight::SEMIBOLD).child("LensFlash"))
                    .child(div().text_color(rgb(DIM)).child("Writes firmware to an M5Stack StopWatch over USB.")),
            )
            .child(div().flex().flex_col().gap_2().child(heading("FACE")).child(ports))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(heading("FIRMWARE"))
                    .child(firmware)
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(button("choose", "Choose File…", LINE, idle).on_click(cx.listener(|this, _, _, cx| {
                                if !this.busy() {
                                    this.choose_file(cx);
                                }
                            })))
                            .child(button("reload", "Check Again", LINE, idle).on_click(cx.listener(|this, _, _, cx| {
                                if !this.busy() {
                                    this.load_releases(cx);
                                    cx.notify();
                                }
                            }))),
                    ),
            )
            .child(check)
            .child(div().flex_1())
            .child(action)
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(460.), px(620.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("LensFlash".into()), ..Default::default() }),
            window_min_size: Some(size(px(400.), px(560.))),
            ..Default::default()
        };
        cx.open_window(options, |_, cx| cx.new(Flasher::new)).detach_and_log_err(cx);
        cx.activate(true);
    });
}
