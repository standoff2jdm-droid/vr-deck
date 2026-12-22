//! Linux StatusNotifierItem (AppIndicator / KDE) system tray via `ksni`.

use std::sync::Arc;

use ksni::blocking::TrayMethods;
use ksni::menu::StandardItem;
use ksni::{Icon, MenuItem, Tray};
use tokio::sync::mpsc::UnboundedSender;
use vr_deck_core::i18n::tr;

use super::icons::render_app_icon_argb32;

#[derive(Clone, Copy, Debug)]
pub enum TrayCommand {
    Show,
    LaunchSuite,
    ToggleOsc,
    OpenWizard,
    Quit,
}

struct VrDeckTray {
    lang: String,
    osc_running: bool,
    icon_pixmap: Vec<Icon>,
    tx: UnboundedSender<TrayCommand>,
}

impl Tray for VrDeckTray {
    fn id(&self) -> String {
        "vr-deck".to_string()
    }

    fn title(&self) -> String {
        "VR Deck".to_string()
    }

    fn icon_name(&self) -> String {
        if self.icon_pixmap.is_empty() {
            "applications-games".to_string()
        } else {
            String::new()
        }
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon_pixmap.clone()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(TrayCommand::Show);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let lang = self.lang.clone();
        let osc_key = if self.osc_running {
            "tray.osc_stop"
        } else {
            "tray.osc_start"
        };
        vec![
            StandardItem {
                label: tr(&lang, "tray.show"),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayCommand::Show);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: tr(&lang, "tray.launch"),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayCommand::LaunchSuite);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: tr(&lang, osc_key),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayCommand::ToggleOsc);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: tr(&lang, "tray.setup"),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayCommand::OpenWizard);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: tr(&lang, "tray.quit"),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayCommand::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub struct TrayHandle {
    inner: Option<ksni::blocking::Handle<VrDeckTray>>,
    _keep: Arc<()>,
}

impl TrayHandle {
    pub fn spawn(lang: &str, tx: UnboundedSender<TrayCommand>) -> Self {
        let icon_pixmap = render_app_icon_argb32(32)
            .map(|data| {
                vec![Icon {
                    width: 32,
                    height: 32,
                    data,
                }]
            })
            .unwrap_or_default();

        let tray = VrDeckTray {
            lang: lang.to_string(),
            osc_running: false,
            icon_pixmap,
            tx,
        };
        let handle = tray.spawn().ok();
        Self {
            inner: handle,
            _keep: Arc::new(()),
        }
    }

    pub fn is_available(&self) -> bool {
        self.inner.is_some()
    }

    pub fn update(&self, lang: &str, osc_running: bool) {
        if let Some(ref h) = self.inner {
            let l = lang.to_string();
            let _ = h.update(move |t| {
                t.lang = l;
                t.osc_running = osc_running;
            });
        }
    }

    pub fn shutdown(&self) {
        if let Some(ref h) = self.inner {
            let _ = h.shutdown();
        }
    }
}
