//! Linux and BSD tray: a StatusNotifierItem served over D-Bus. KDE shows these natively; GNOME
//! needs an AppIndicator extension.

use super::*;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::MenuItem;
use rendrix_js::desktop::{find_menu_item, TrayMenuItem};

struct Item {
    spec: TraySpec,
    icon: ksni::Icon,
    tx: Sender<DesktopEvent>,
}

fn icon(bytes: Option<&[u8]>) -> Result<ksni::Icon, String> {
    let (mut data, width, height) = icon_rgba(bytes)?;
    for pixel in data.chunks_exact_mut(4) {
        pixel.rotate_right(1); // RGBA → ARGB in network byte order
    }
    Ok(ksni::Icon { width: width as i32, height: height as i32, data })
}

fn menu(items: &[TrayMenuItem]) -> Vec<MenuItem<Item>> {
    items
        .iter()
        .map(|item| {
            // `_` marks a mnemonic in D-Bus menus.
            let label = item.label.replace('_', "__");
            if item.separator {
                MenuItem::Separator
            } else if !item.submenu.is_empty() {
                SubMenu { label, enabled: item.enabled, submenu: menu(&item.submenu), ..Default::default() }.into()
            } else if let Some(checked) = item.checked {
                let id = item.id.clone();
                CheckmarkItem {
                    label,
                    enabled: item.enabled,
                    checked,
                    activate: Box::new(move |tray: &mut Item| {
                        if let Some(i) = find_menu_item(&mut tray.spec.menu, &id) {
                            i.checked = i.checked.map(|c| !c);
                        }
                        let _ = tray.tx.send(DesktopEvent::TraySelect(id.clone()));
                    }),
                    ..Default::default()
                }
                .into()
            } else {
                let id = item.id.clone();
                StandardItem {
                    label,
                    enabled: item.enabled,
                    activate: Box::new(move |tray: &mut Item| {
                        let _ = tray.tx.send(DesktopEvent::TraySelect(id.clone()));
                    }),
                    ..Default::default()
                }
                .into()
            }
        })
        .collect()
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        format!("rendrix-{}", std::process::id())
    }
    fn title(&self) -> String {
        self.spec.tooltip.clone()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.icon.clone()]
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: self.spec.tooltip.clone(), ..Default::default() }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(DesktopEvent::TrayClick);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        menu(&self.spec.menu)
    }
}

pub struct Tray(Handle<Item>);

pub fn route() {}

impl Tray {
    pub fn new(spec: &TraySpec, tx: Sender<DesktopEvent>) -> Result<Tray, String> {
        let item = Item { spec: spec.clone(), icon: icon(spec.icon.as_deref())?, tx };
        item.spawn().map(Tray).map_err(|e| format!("could not create the tray icon (is a StatusNotifier host running?): {e}"))
    }

    pub fn update(&mut self, spec: &TraySpec) -> Result<(), String> {
        let icon = icon(spec.icon.as_deref())?;
        let spec = spec.clone();
        self.0
            .update(move |item| {
                item.spec = spec;
                item.icon = icon;
            })
            .ok_or_else(|| "the tray service has stopped".to_string())
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.0.shutdown().wait();
    }
}
