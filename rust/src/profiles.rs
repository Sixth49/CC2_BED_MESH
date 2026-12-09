use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
pub struct StoredProfile {
    pub host: String,
    pub name: String,
    pub protected_password: String,
}

impl fmt::Debug for StoredProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredProfile")
            .field("host", &self.host)
            .field("name", &self.name)
            .field("protected_password", &"<redacted>")
            .finish()
    }
}

#[derive(Clone)]
pub struct Profile {
    pub host: String,
    pub name: String,
    pub password: String,
}

impl fmt::Debug for Profile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Profile")
            .field("host", &self.host)
            .field("name", &self.name)
            .field("password", &"<redacted>")
            .finish()
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum CryptOperation {
    Protect,
    Unprotect,
}

#[cfg(windows)]
fn crypt(input: &[u8], operation: CryptOperation) -> Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    struct LocalBuffer(*mut u8);
    impl Drop for LocalBuffer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: DPAPI allocated this non-null buffer with LocalAlloc; it is freed once.
                unsafe {
                    LocalFree(self.0.cast());
                }
            }
        }
    }

    let source_length =
        u32::try_from(input.len()).context("Пароль слишком длинный для Windows DPAPI.")?;
    let mut source_buffer = input.to_vec();
    let source = CRYPT_INTEGER_BLOB {
        cbData: source_length,
        pbData: source_buffer.as_mut_ptr(),
    };
    let mut target = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: both blobs remain valid for the call, UI is disabled, and optional
    // parameters are null as permitted by the DPAPI contract.
    let ok = unsafe {
        match operation {
            CryptOperation::Protect => CryptProtectData(
                &source,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut target,
            ),
            CryptOperation::Unprotect => CryptUnprotectData(
                &source,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut target,
            ),
        }
    };
    if ok == 0 {
        bail!("Windows DPAPI не смог обработать сохранённый пароль.");
    }
    let target_length = target.cbData as usize;
    let target = LocalBuffer(target.pbData);
    if target.0.is_null() {
        if target_length == 0 {
            return Ok(Vec::new());
        }
        bail!("Windows DPAPI вернул некорректный буфер.");
    }
    // SAFETY: successful DPAPI returned a buffer of exactly cbData bytes. The
    // guard keeps it alive during copying and releases it on every return path.
    let result = unsafe { std::slice::from_raw_parts(target.0, target_length).to_vec() };
    Ok(result)
}

#[cfg(windows)]
pub fn protect_password(password: &str) -> Result<String> {
    Ok(BASE64.encode(crypt(password.as_bytes(), CryptOperation::Protect)?))
}
#[cfg(not(windows))]
pub fn protect_password(_: &str) -> Result<String> {
    bail!("Сохранение пароля поддерживается только в Windows.")
}
#[cfg(windows)]
pub fn unprotect_password(encoded: &str) -> Result<String> {
    Ok(String::from_utf8(crypt(
        &BASE64.decode(encoded)?,
        CryptOperation::Unprotect,
    )?)?)
}
#[cfg(not(windows))]
pub fn unprotect_password(_: &str) -> Result<String> {
    bail!("Чтение пароля поддерживается только в Windows.")
}

fn settings_path(root: &Path) -> PathBuf {
    root.join("settings.json")
}

fn read_stored(root: &Path) -> Result<Vec<StoredProfile>> {
    let path = settings_path(root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("Не удалось прочитать профили: {}", path.display()))?;
    let document: serde_json::Value = serde_json::from_str(&content)
        .with_context(|| format!("Повреждён файл профилей: {}", path.display()))?;
    serde_json::from_value(document["profiles"].clone())
        .with_context(|| format!("Некорректный список профилей: {}", path.display()))
}

fn write_stored(root: &Path, profiles: &mut [StoredProfile]) -> Result<()> {
    profiles.sort_by(|a, b| a.name.cmp(&b.name).then(a.host.cmp(&b.host)));
    std::fs::create_dir_all(root)?;
    let path = settings_path(root);
    let temporary = root.join("settings.json.tmp");
    let content = serde_json::to_string_pretty(&serde_json::json!({"profiles":profiles}))?;
    {
        let mut file = std::fs::File::create(&temporary)
            .with_context(|| format!("Не удалось создать {}", temporary.display()))?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
    }
    if let Err(error) = std::fs::rename(&temporary, &path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error)
            .with_context(|| format!("Не удалось атомарно обновить {}", path.display()));
    }
    Ok(())
}

pub fn load(root: &Path) -> Result<Vec<Profile>> {
    read_stored(root)?
        .into_iter()
        .map(|item| {
            Ok(Profile {
                host: item.host.clone(),
                name: item.name,
                password: unprotect_password(&item.protected_password)?,
            })
        })
        .collect()
}

pub fn save(root: &Path, host: &str, name: &str, password: &str) -> Result<()> {
    let host = host.trim();
    if host.is_empty() || password.is_empty() {
        bail!("Для сохранения профиля нужны IP-адрес и пароль.");
    }
    let mut profiles = read_stored(root)?;
    let previous = profiles
        .iter()
        .find(|item| item.host == host)
        .map(|item| item.name.clone());
    profiles.retain(|item| item.host != host);
    profiles.push(StoredProfile {
        host: host.into(),
        name: if name.trim().is_empty() {
            previous.unwrap_or_else(|| host.into())
        } else {
            name.trim().into()
        },
        protected_password: protect_password(password)?,
    });
    write_stored(root, &mut profiles)
}

pub fn rename(root: &Path, host: &str, name: &str) -> Result<()> {
    if name.trim().is_empty() {
        bail!("Название принтера не может быть пустым.");
    }
    let mut profiles = read_stored(root)?;
    let profile = profiles
        .iter_mut()
        .find(|item| item.host == host)
        .ok_or_else(|| anyhow::anyhow!("Сохранённый принтер не найден."))?;
    profile.name = name.trim().into();
    write_stored(root, &mut profiles)
}

pub fn delete(root: &Path, host: &str) -> Result<()> {
    let mut profiles = read_stored(root)?;
    let old_len = profiles.len();
    profiles.retain(|item| item.host != host);
    if old_len == profiles.len() {
        bail!("Сохранённый принтер не найден.");
    }
    write_stored(root, &mut profiles)
}

#[cfg(all(test, windows))]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_and_settings_round_trip() {
        let password = "TestPassword-тест-🔒";
        let protected = protect_password(password).unwrap();
        assert_ne!(protected, password);
        assert_eq!(unprotect_password(&protected).unwrap(), password);

        let root = Path::new("../build/rust-profile-test");
        if root.exists() {
            std::fs::remove_dir_all(root).unwrap();
        }
        save(root, "192.0.2.1", "Тестовый принтер", password).unwrap();
        let stored = std::fs::read_to_string(root.join("settings.json")).unwrap();
        assert!(!stored.contains(password));
        let profiles = load(root).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].password, password);
        assert_eq!(profiles[0].host, "192.0.2.1");
        assert_eq!(profiles[0].name, "Тестовый принтер");

        save(root, " 192.0.2.1 ", "Обновлённый принтер", "new-secret").unwrap();
        let updated = load(root).unwrap();
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].name, "Обновлённый принтер");
        assert_eq!(updated[0].password, "new-secret");
    }

    #[test]
    fn malformed_profiles_are_reported_without_overwriting_the_file() {
        let root = Path::new("../build/rust-profile-malformed-test");
        if root.exists() {
            std::fs::remove_dir_all(root).unwrap();
        }
        std::fs::create_dir_all(root).unwrap();
        let path = root.join("settings.json");
        let malformed = r#"{"profiles":[{"host":"192.0.2.1","name":42}]}"#;
        std::fs::write(&path, malformed).unwrap();

        assert!(load(root).is_err());
        assert!(save(root, "192.0.2.2", "Новый", "secret").is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), malformed);
    }

    #[test]
    fn debug_output_redacts_password_material() {
        let profile = Profile {
            host: "192.0.2.1".into(),
            name: "Принтер".into(),
            password: "plain-secret".into(),
        };
        let stored = StoredProfile {
            host: profile.host.clone(),
            name: profile.name.clone(),
            protected_password: "encrypted-secret".into(),
        };
        assert!(!format!("{profile:?}").contains("plain-secret"));
        assert!(!format!("{stored:?}").contains("encrypted-secret"));
    }
}
