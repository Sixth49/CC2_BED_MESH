use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Ru,
    En,
}

impl Language {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ru => "ru",
            Self::En => "en",
        }
    }

    pub const fn native_name(self) -> &'static str {
        match self {
            Self::Ru => "Русский",
            Self::En => "English",
        }
    }

    pub fn load(root: &Path) -> Self {
        Self::load_with_default(root, Self::system)
    }

    fn load_with_default(root: &Path, default: impl FnOnce() -> Self) -> Self {
        fs::read(root.join("ui_preferences.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Preferences>(&bytes).ok())
            .map_or_else(default, |preferences| preferences.language)
    }

    pub fn save(self, root: &Path) -> io::Result<()> {
        let mut preferences = Preferences::load(root, self);
        preferences.language = self;
        preferences.save(root)
    }

    #[cfg(windows)]
    fn system() -> Self {
        // SAFETY: GetUserDefaultUILanguage takes no arguments and returns a LANGID.
        let language = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        match language & 0x03ff {
            0x19 => Self::Ru,
            0 => Self::default(),
            _ => Self::En,
        }
    }

    #[cfg(not(windows))]
    fn system() -> Self {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty())
            .map_or_else(Self::default, |value| {
                match value.split(['-', '_', '.', '@']).next() {
                    Some("ru") => Self::Ru,
                    _ => Self::En,
                }
            })
    }

    pub fn describe(self, error: &anyhow::Error) -> String {
        error
            .chain()
            .map(|cause| {
                cause
                    .downcast_ref::<Message>()
                    .map_or_else(|| cause.to_string(), |message| message.render(self))
            })
            .collect::<Vec<_>>()
            .join(": ")
    }

    fn choose(self, ru: &'static str, en: Option<&'static str>) -> &'static str {
        match self {
            Self::Ru => ru,
            Self::En => en.filter(|value| !value.is_empty()).unwrap_or(ru),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct Preferences {
    pub language: Language,
    #[serde(default)]
    pub theme: Theme,
}

impl Preferences {
    pub fn load(root: &Path, language: Language) -> Self {
        fs::read(root.join("ui_preferences.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Self {
                language,
                theme: Theme::Dark,
            })
    }

    pub fn save(self, root: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&self)?;
        let path = root.join("ui_preferences.json");
        let temporary = root.join(format!("ui_preferences_{}.tmp", crate::capture::stamp()));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let result = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        let result = result.and_then(|()| fs::rename(&temporary, path));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

macro_rules! catalog {
    ($($key:ident => $ru:literal, $en:literal;)*) => {
        #[derive(Clone, Copy, Debug)]
        pub enum Key {
            $($key,)*
        }

        impl Key {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$key,)*];

            fn pair(self) -> (&'static str, &'static str) {
                match self {
                    $(Self::$key => ($ru, $en),)*
                }
            }

            pub(crate) fn from_name(name: &str) -> Option<Self> {
                match name {
                    $(stringify!($key) => Some(Self::$key),)*
                    _ => None,
                }
            }

            pub fn text(self, language: Language) -> &'static str {
                let (ru, en) = self.pair();
                language.choose(ru, Some(en))
            }
        }
    };
}

include!("translations.rs");

#[derive(Debug)]
pub enum Argument {
    Text(String),
    Key(Key),
    Error(anyhow::Error),
    List(Vec<Message>),
}

#[derive(Debug)]
pub struct Message {
    key: Key,
    arguments: Vec<Argument>,
    cause: Option<anyhow::Error>,
}

impl From<Key> for Message {
    fn from(key: Key) -> Self {
        Self::new(key, Vec::new())
    }
}

impl Message {
    pub fn new(key: Key, arguments: Vec<Argument>) -> Self {
        Self {
            key,
            arguments,
            cause: None,
        }
    }

    pub fn render(&self, language: Language) -> String {
        language.format(self.key, &self.arguments)
    }
}

impl Language {
    pub fn format(self, key: Key, arguments: &[Argument]) -> String {
        let mut template = key.text(self);
        let mut result = String::with_capacity(template.len());
        while let Some((before, after)) = template.split_once('{') {
            result.push_str(before);
            let Some((index, rest)) = after.split_once('}') else {
                result.push('{');
                result.push_str(after);
                return result;
            };
            match index
                .parse::<usize>()
                .ok()
                .and_then(|index| arguments.get(index))
            {
                Some(Argument::Text(text)) => result.push_str(text),
                Some(Argument::Key(key)) => result.push_str(key.text(self)),
                Some(Argument::Error(error)) => result.push_str(&self.describe(error)),
                Some(Argument::List(messages)) => {
                    for (index, message) in messages.iter().enumerate() {
                        if index != 0 {
                            result.push_str("; ");
                        }
                        result.push_str(&message.render(self));
                    }
                }
                None => {
                    result.push('{');
                    result.push_str(index);
                    result.push('}');
                }
            }
            template = rest;
        }
        result.push_str(template);
        result
    }
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render(Language::Ru))
    }
}

impl std::error::Error for Message {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_ref().map(|cause| cause.as_ref())
    }
}

/// Keep context typed so that the entire diagnostic chain can be rendered later.
pub(crate) trait LocalizedContext<T> {
    fn with_localized_context(self, message: impl FnOnce() -> Message) -> anyhow::Result<T>;

    fn localized_context(self, message: Message) -> anyhow::Result<T>
    where
        Self: Sized,
    {
        self.with_localized_context(|| message)
    }
}

impl<T, E: Into<anyhow::Error>> LocalizedContext<T> for Result<T, E> {
    fn with_localized_context(self, message: impl FnOnce() -> Message) -> anyhow::Result<T> {
        self.map_err(|cause| {
            let mut message = message();
            message.cause = Some(cause.into());
            message.into()
        })
    }
}

impl<T> LocalizedContext<T> for Option<T> {
    fn with_localized_context(self, message: impl FnOnce() -> Message) -> anyhow::Result<T> {
        self.ok_or_else(|| message().into())
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn catalog_has_complete_translations_and_matching_parameters() {
        fn parameters(text: &str) -> BTreeSet<usize> {
            text.match_indices('{')
                // Plotly hover tokens are interpreted by the chart, not by Language::format.
                .filter(|(index, _)| !text[..*index].ends_with('%'))
                .map(|(index, _)| {
                    text[index + 1..]
                        .split_once('}')
                        .unwrap()
                        .0
                        .parse()
                        .unwrap()
                })
                .collect()
        }
        for &key in Key::ALL {
            let (ru, en) = key.pair();
            assert!(!ru.trim().is_empty(), "{key:?}");
            assert!(!en.trim().is_empty(), "{key:?}");
            assert_eq!(parameters(ru), parameters(en), "{key:?}");
        }
        assert_eq!(Key::Ready.text(Language::Ru), "Готово к работе");
        assert_eq!(Key::Ready.text(Language::En), "Ready");
        assert_eq!(Language::En.choose("резерв", None), "резерв");
        assert_eq!(Language::En.choose("резерв", Some("")), "резерв");
    }

    #[test]
    fn status_and_error_chain_render_in_the_current_language() {
        let status = Message::new(Key::PrinterState, vec![Argument::Key(Key::Idle)]);
        assert_eq!(status.render(Language::Ru), "Состояние: Свободен.");
        assert_eq!(status.render(Language::En), "Status: Idle.");

        let failure = Err::<(), _>(io::Error::other("technical detail {0}"))
            .localized_context(Message::from(Key::MqttSubscribeFailed))
            .localized_context(Message::from(Key::MqttWorkerFailed))
            .unwrap_err();
        assert_eq!(
            Language::En.describe(&failure),
            "The MQTT worker failed: Could not subscribe to MQTT: technical detail {0}"
        );
    }

    #[test]
    fn preferences_round_trip_without_touching_profiles() {
        let root =
            std::env::temp_dir().join(format!("cc2-preferences-{}", crate::capture::stamp()));
        fs::create_dir(&root).unwrap();
        let profiles = root.join("settings.json");
        let existing = r#"{"profiles":[]}"#;
        fs::write(&profiles, existing).unwrap();
        assert_eq!(
            Language::load_with_default(&root, || Language::En),
            Language::En
        );
        assert_eq!(
            Language::load_with_default(&root, || Language::Ru),
            Language::Ru
        );

        assert_eq!(Preferences::load(&root, Language::Ru).theme, Theme::Dark);
        Preferences {
            language: Language::Ru,
            theme: Theme::Light,
        }
        .save(&root)
        .unwrap();
        Language::En.save(&root).unwrap();
        assert_eq!(Preferences::load(&root, Language::Ru).theme, Theme::Light);
        assert_eq!(
            Language::load_with_default(&root, || Language::Ru),
            Language::En
        );
        Language::Ru.save(&root).unwrap();
        assert_eq!(
            Language::load_with_default(&root, || Language::En),
            Language::Ru
        );

        for invalid in [r#"{"language":"xx"}"#, "{broken"] {
            fs::write(root.join("ui_preferences.json"), invalid).unwrap();
            assert_eq!(
                Language::load_with_default(&root, || Language::Ru),
                Language::Ru
            );
        }
        assert_eq!(fs::read_to_string(profiles).unwrap(), existing);
        fs::remove_dir_all(root).unwrap();
    }
}
