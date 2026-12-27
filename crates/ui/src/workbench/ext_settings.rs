//! What the user can adjust per extension: the settings it declares (on its card) and the
//! shortcuts it suggests (shown there, changed in Settings > Keyboard).
use super::settings_view::{KEYBOARD_TAB, MAX_CHIPS};
use super::{Screen, Workbench};
use crate::keymap::{self, ExtKey, ExtShortcut};
use crate::widgets::{self, chip};
use extensions::{Installed, Manifest, SettingContribution, SettingType, MAX_SETTING_TEXT};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::{BTreeMap, HashMap};

/// Setting key -> what the user chose. Defaults are not stored.
type Values = BTreeMap<String, String>;

#[derive(Default)]
pub(crate) struct ExtSettings {
    stored: HashMap<String, Values>,
    /// The extension whose settings are shown on its card.
    open: Option<String>,
    /// Text boxes of the open extension, by setting key.
    inputs: HashMap<String, Entity<InputState>>,
}

impl ExtSettings {
    pub fn is_open(&self, id: &str) -> bool {
        self.open.as_deref() == Some(id)
    }

    fn value(&self, id: &str, s: &SettingContribution) -> String {
        let stored = self.stored.get(id).and_then(|v| v.get(&s.key));
        s.resolve(stored.map(String::as_str))
    }
}

/// The key in the app's settings table an extension's values are saved under, as JSON.
fn db_key(id: &str) -> String {
    format!("ext_settings:{id}")
}

/// Reads saved values; anything that is not a text value is dropped.
fn parse_values(text: &str) -> Values {
    match serde_json::from_str(text) {
        Ok(serde_json::Value::Object(o)) => o
            .into_iter()
            .filter_map(|(k, v)| Some((k, v.as_str()?.to_string())))
            .collect(),
        _ => Values::new(),
    }
}

/// `values` after setting `key` to `raw`, or `None` if that is not a valid value. A default
/// is not stored, so a new default in an update reaches everyone who did not change it.
fn changed(
    declared: &[SettingContribution],
    mut values: Values,
    key: &str,
    raw: &str,
) -> Option<Values> {
    let s = declared.iter().find(|s| s.key == key)?;
    if !s.accepts(raw) {
        return None;
    }
    values.retain(|k, _| declared.iter().any(|d| d.key == *k));
    if raw == s.default_value() {
        values.remove(key);
    } else {
        values.insert(key.to_string(), raw.to_string());
    }
    Some(values)
}

/// An extension's commands with the shortcuts it suggests.
fn ext_keys(m: &Manifest) -> impl Iterator<Item = ExtKey> + '_ {
    let c = &m.contributes;
    c.commands.iter().map(|cmd| ExtKey {
        id: cmd.id.clone(),
        title: cmd.title.clone(),
        ext_name: m.name.clone(),
        default: c
            .keybindings
            .iter()
            .find(|k| k.command == cmd.id)
            .map(|k| k.key.clone())
            .unwrap_or_default(),
    })
}

fn number_hint(s: &SettingContribution) -> String {
    match (s.min, s.max) {
        (Some(a), Some(b)) => format!("a whole number from {a} to {b}"),
        (Some(a), None) => format!("a whole number, at least {a}"),
        (None, Some(b)) => format!("a whole number, at most {b}"),
        (None, None) => "a whole number".into(),
    }
}

impl Workbench {
    fn stored_ext_values(&self, id: &str) -> Values {
        let text = self.db.get_setting(&db_key(id)).ok().flatten();
        parse_values(&text.unwrap_or_default())
    }

    /// Reads the saved values of all extensions and hands them to the loaded ones.
    pub(crate) fn load_ext_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ext_settings.stored.clear();
        for inst in &self.extensions {
            let m = &inst.manifest;
            if m.contributes.settings.is_empty() {
                continue;
            }
            let values = self.stored_ext_values(&m.id);
            let now = extensions::resolve_settings(&m.contributes.settings, &values);
            self.ext.runtime.set_settings(&m.id, now);
            self.ext_settings.stored.insert(m.id.clone(), values);
        }
        // An update may have changed what is declared.
        self.make_ext_inputs(window, cx);
    }

    /// Gives the keymap the commands of the loaded extensions, the oldest install first.
    pub(crate) fn sync_ext_keys(&mut self, cx: &mut Context<Self>) {
        let keys = self.ext_keys_with(None);
        self.keymap.set_ext(keys, keymap::reserved(cx));
        keymap::install(&self.keymap, cx);
    }

    /// The commands of the loaded extensions; with `new`, as if that one was installed too.
    fn ext_keys_with(&self, new: Option<&Manifest>) -> Vec<ExtKey> {
        let loaded = |i: &&Installed| self.ext.commands.iter().any(|c| c.ext_id == i.manifest.id);
        let mut list: Vec<_> = self
            .extensions
            .iter()
            .filter(loaded)
            .map(|i| (i.installed_at, &i.manifest))
            .collect();
        if let Some(new) = new {
            // An update keeps its place in the order.
            let old = self.extensions.iter().find(|i| i.manifest.id == new.id);
            list.retain(|(_, m)| m.id != new.id);
            list.push((old.map_or(u64::MAX, |i| i.installed_at), new));
        }
        list.sort_by(|a, b| (a.0, &a.1.id).cmp(&(b.0, &b.1.id)));
        list.into_iter().flat_map(|(_, m)| ext_keys(m)).collect()
    }

    /// Forgets the settings and shortcuts of an extension the user removed.
    pub(crate) fn forget_ext(&mut self, id: &str) {
        let _ = self.db.set_setting(&db_key(id), "");
        self.keymap.forget_ext(id);
        let _ = self.db.set_setting(keymap::SETTING, &self.keymap.to_json());
        if self.ext_settings.is_open(id) {
            self.ext_settings.open = None;
        }
    }

    /// Runs the command a shortcut stands for.
    pub(crate) fn run_ext_shortcut(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ext = self.ext.commands.iter().find(|c| c.cmd.id == id);
        if let Some(ext_id) = ext.map(|c| c.ext_id.clone()) {
            self.run_ext_command(ext_id, id.to_string(), String::new(), window, cx);
        }
    }

    // ---- settings ----

    pub(crate) fn toggle_ext_settings(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ext_settings.open = (!self.ext_settings.is_open(id)).then(|| id.to_string());
        self.make_ext_inputs(window, cx);
        cx.notify();
    }

    /// Creates the text boxes of the open extension's text and number settings.
    fn make_ext_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ext_settings.inputs.clear();
        let Some(id) = self.ext_settings.open.clone() else {
            return;
        };
        let Some(inst) = self.extensions.iter().find(|i| i.manifest.id == id) else {
            return;
        };
        for s in inst.manifest.contributes.settings.clone() {
            if !matches!(s.kind, SettingType::Text | SettingType::Number) {
                continue;
            }
            let value = self.ext_settings.value(&id, &s);
            let input = cx.new(|cx| {
                let mut i = InputState::new(window, cx);
                i.set_value(value, window, cx);
                i
            });
            let (ext, key) = (id.clone(), s.key.clone());
            cx.subscribe_in(
                &input,
                window,
                move |this, e, ev: &InputEvent, _window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let v = e.read(cx).value().to_string();
                        this.set_ext_setting(&ext, &key, &v, cx);
                    }
                },
            )
            .detach();
            self.ext_settings.inputs.insert(s.key, input);
        }
    }

    /// Saves a value if it is valid; it counts from the extension's next call on.
    fn set_ext_setting(&mut self, id: &str, key: &str, raw: &str, cx: &mut Context<Self>) {
        let Some(inst) = self.extensions.iter().find(|i| i.manifest.id == id) else {
            return;
        };
        let declared = &inst.manifest.contributes.settings;
        // Read again: another window may have changed a different setting.
        if let Some(values) = changed(declared, self.stored_ext_values(id), key, raw) {
            let json = serde_json::to_string(&values).unwrap_or_default();
            if let Err(e) = self.db.set_setting(&db_key(id), &json) {
                self.ext_notice = format!("Could not save the setting: {e}");
            }
            let now = extensions::resolve_settings(declared, &values);
            self.ext.runtime.set_settings(id, now);
            self.ext_settings.stored.insert(id.to_string(), values);
        }
        cx.notify();
    }

    /// Sets a value from a button and shows it in the text box, if there is one.
    fn put_ext_setting(
        &mut self,
        id: &str,
        key: &str,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_ext_setting(id, key, &value, cx);
        if let Some(input) = self.ext_settings.inputs.get(key) {
            input.update(cx, |i, cx| i.set_value(value, window, cx));
        }
    }

    /// The settings of the open extension, one row each.
    pub(crate) fn ext_settings_rows(&self, m: &Manifest, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut list = div()
            .flex()
            .flex_col()
            .gap_3()
            .py_2()
            .border_t_1()
            .border_b_1()
            .border_color(theme.border);
        for s in &m.contributes.settings {
            list = list.child(self.ext_setting_row(&m.id, s, &theme, cx));
        }
        list.into_any_element()
    }

    fn ext_setting_row(
        &self,
        id: &str,
        s: &SettingContribution,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let value = self.ext_settings.value(id, s);
        let eid = |part: &str| SharedString::from(format!("ext-{part}-{id}-{}", s.key));
        // A click that sets a value.
        let put = |value: String| {
            let (id, key) = (id.to_string(), s.key.clone());
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.put_ext_setting(&id, &key, value.clone(), window, cx)
            }
        };
        let input = self.ext_settings.inputs.get(&s.key);
        let typed = input.map(|i| i.read(cx).value().to_string());
        let mut problem = None;
        let control: AnyElement = match s.kind {
            SettingType::Boolean => {
                let set = put((value != "true").to_string());
                Switch::new(eid("switch"))
                    .checked(value == "true")
                    .on_click(cx.listener(move |this, _: &bool, window, cx| set(this, window, cx)))
                    .into_any_element()
            }
            SettingType::Text => {
                if typed.is_some_and(|t| !s.accepts(&t)) {
                    problem = Some(format!(
                        "Not saved: use at most {MAX_SETTING_TEXT} characters."
                    ));
                }
                let input = input.map(|i| Input::new(i).small());
                div().w(px(260.)).children(input).into_any_element()
            }
            SettingType::Number => {
                if typed.is_some_and(|t| !s.accepts(&t)) {
                    problem = Some(format!("Not saved: enter {}.", number_hint(s)));
                }
                let n = value.parse::<i64>().unwrap_or(0);
                let (min, max) = s.range();
                let (less, more) = (put((n - 1).to_string()), put((n + 1).to_string()));
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(eid("less"))
                            .xsmall()
                            .icon(Icon::new(IconName::Minus))
                            .disabled(n <= min)
                            .on_click(
                                cx.listener(move |this, _, window, cx| less(this, window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .w(px(110.))
                            .children(input.map(|i| Input::new(i).small())),
                    )
                    .child(
                        Button::new(eid("more"))
                            .xsmall()
                            .icon(Icon::new(IconName::Plus))
                            .disabled(n >= max)
                            .on_click(
                                cx.listener(move |this, _, window, cx| more(this, window, cx)),
                            ),
                    )
                    .into_any_element()
            }
            SettingType::Choice if s.options.len() > MAX_CHIPS => {
                let current = s.options.iter().find(|o| o.value == value);
                let label = current.map(|o| o.label.clone()).unwrap_or_default();
                let items: Vec<_> = s
                    .options
                    .iter()
                    .map(|o| (o.label.clone(), o.value == value, put(o.value.clone())))
                    .collect();
                let me = cx.entity().downgrade();
                Button::new(eid("pick"))
                    .small()
                    .label(label)
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _w, _cx| {
                        for (label, on, set) in &items {
                            let (me, set) = (me.clone(), set.clone());
                            menu =
                                menu.item(PopupMenuItem::new(label.clone()).checked(*on).on_click(
                                    move |_, window, cx| {
                                        me.update(cx, |this, cx| set(this, window, cx)).ok();
                                    },
                                ));
                        }
                        menu
                    })
                    .into_any_element()
            }
            SettingType::Choice => {
                let mut row = div().flex().flex_wrap().gap_1p5().justify_end();
                for (i, o) in s.options.iter().enumerate() {
                    let set = put(o.value.clone());
                    row = row.child(chip(
                        (eid("option"), i),
                        o.label.clone(),
                        o.value == value,
                        theme,
                        cx.listener(move |this, _, window, cx| set(this, window, cx)),
                    ));
                }
                row.into_any_element()
            }
        };
        let reset = (value != s.default_value()).then(|| {
            let set = put(s.default_value());
            widgets::icon_button(eid("reset"), IconName::RotateCcw, "Reset to default")
                .xsmall()
                .on_click(cx.listener(move |this, _, window, cx| set(this, window, cx)))
        });
        div()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(s.title.clone()),
                            )
                            .children(reset),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(s.description.clone()),
                    )
                    .children(problem.map(|p| div().text_xs().text_color(theme.danger).child(p))),
            )
            .child(div().flex_none().max_w(relative(0.6)).child(control))
            .into_any_element()
    }

    // ---- shortcuts ----

    /// A shortcut with its command, and why it does not work if something else has the keys.
    fn shortcut_line(title: &str, s: &ExtShortcut, theme: &Theme) -> Div {
        let row = div().flex().flex_wrap().items_center().gap_2().text_sm();
        let row = row
            .child(Self::key_caps(&s.keys, theme))
            .child(title.to_string());
        row.children(s.taken_by.as_ref().map(|other| {
            div()
                .text_xs()
                .text_color(theme.warning)
                .child(format!("already used by {other}, so it does not work here"))
        }))
    }

    /// For the install review: the shortcuts the extension would get, and those it would not.
    pub(crate) fn review_shortcuts(&self, m: &Manifest, theme: &Theme) -> Option<AnyElement> {
        if m.contributes.keybindings.is_empty() {
            return None;
        }
        let mut keymap = self.keymap.clone();
        keymap.preview_ext(self.ext_keys_with(Some(m)));
        let live = keymap.ext_shortcuts();
        let mut list = div().flex().flex_col().gap_1().child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child("Shortcuts it wants:"),
        );
        for k in ext_keys(m).filter(|k| !k.default.is_empty()) {
            let mut s = live.get(&k.id).cloned().unwrap_or_default();
            // On an update the user may have chosen other keys, or none.
            let changed = !keymap.is_default(&k.id);
            if changed {
                s = ExtShortcut {
                    keys: k.default.clone(),
                    taken_by: None,
                };
            }
            list = list.child(
                Self::shortcut_line(&k.title, &s, theme).children(changed.then(|| {
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("your own choice stays")
                })),
            );
        }
        Some(
            list.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("You can change or remove them in Settings > Keyboard."),
            )
            .into_any_element(),
        )
    }

    /// For an extension's card: its shortcuts, and which of them something else has.
    pub(crate) fn ext_shortcut_lines(&self, m: &Manifest, theme: &Theme) -> Option<AnyElement> {
        let live = self.keymap.ext_shortcuts();
        let lines: Vec<_> = m
            .contributes
            .commands
            .iter()
            .filter_map(|c| Some((c, live.get(&c.id).filter(|s| !s.keys.is_empty())?)))
            .map(|(c, s)| Self::shortcut_line(&c.title, s, theme))
            .collect();
        (!lines.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(lines)
                .into_any_element()
        })
    }

    /// Opens Settings > Keyboard at an extension's commands.
    pub(crate) fn show_ext_keys(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keys_filter
            .update(cx, |f, cx| f.set_value(name, window, cx));
        self.settings_tab = KEYBOARD_TAB;
        self.screen = Screen::Settings;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared() -> Vec<SettingContribution> {
        let m = Manifest::parse(
            r#"
id = "t.ext"
name = "T"
version = "1.0.0"
author = "T"
api = 2
[contributes]
settings = [
  { key = "times", type = "number", title = "Times", default = 1, min = 1, max = 5 },
  { key = "name", type = "text", title = "Name", default = "" },
]
commands = [{ id = "t.ext.a", title = "A" }, { id = "t.ext.b", title = "B" }]
keybindings = [{ command = "t.ext.b", key = "ctrl-alt-j" }]
[wasm]
module = "ext.wasm"
permissions = ["commands"]
"#,
        )
        .unwrap();
        let keys: Vec<_> = ext_keys(&m).map(|k| (k.id, k.default)).collect();
        assert_eq!(
            keys,
            [
                ("t.ext.a".to_string(), String::new()),
                ("t.ext.b".to_string(), "ctrl-alt-j".to_string())
            ]
        );
        m.contributes.settings
    }

    #[core::prelude::v1::test]
    fn only_valid_changes_are_stored_and_defaults_are_not() {
        let d = declared();
        let v = changed(&d, Values::new(), "times", "3").unwrap();
        assert_eq!(v["times"], "3");
        assert!(changed(&d, v.clone(), "times", "9").is_none());
        assert!(changed(&d, v.clone(), "nope", "1").is_none());
        let v = changed(&d, v, "name", "Ada").unwrap();
        let mut v = changed(&d, v, "times", "1").unwrap();
        assert_eq!(v.keys().collect::<Vec<_>>(), ["name"]);
        // Values of settings an update removed go away with the next change.
        v.insert("old".into(), "x".into());
        let v = changed(&d, v, "times", "2").unwrap();
        assert_eq!(v.keys().collect::<Vec<_>>(), ["name", "times"]);
    }

    #[core::prelude::v1::test]
    fn broken_saved_values_do_not_matter() {
        for bad in ["", "not json", "[]", "3"] {
            assert!(parse_values(bad).is_empty(), "{bad}");
        }
        let v = parse_values(r#"{"times": 4, "name": "Ada"}"#);
        assert_eq!(v, Values::from([("name".into(), "Ada".into())]));
    }
}
