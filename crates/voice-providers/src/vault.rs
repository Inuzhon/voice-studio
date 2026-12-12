//! Generic credentials, local to the current Windows user. No keys in the project.
use anyhow::{Result, bail, ensure};
#[cfg(windows)]
use windows_sys::Win32::Security::Credentials::*;

#[cfg(windows)]
fn target(provider: &str) -> Vec<u16> {
    format!("VIctory.VoiceStudio/{provider}\0")
        .encode_utf16()
        .collect()
}

#[cfg(windows)]
pub(super) fn read(provider: &str) -> Result<String> {
    let mut ptr = std::ptr::null_mut();
    // SAFETY: null terminated target and a writable result pointer.
    ensure!(
        unsafe { CredReadW(target(provider).as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) } != 0
            && !ptr.is_null(),
        "Сначала сохрани ключ {provider}"
    );
    // SAFETY: Windows owns the blob until CredFree. Copy before releasing it.
    let bytes = unsafe {
        let c = &*ptr;
        let copy = if (1..=2048).contains(&c.CredentialBlobSize) && !c.CredentialBlob.is_null() {
            std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
        } else {
            vec![]
        };
        CredFree(ptr.cast());
        copy
    };
    ensure!(valid(&bytes), "Проверь ключ {provider}");
    Ok(String::from_utf8(bytes)?)
}

fn valid(bytes: &[u8]) -> bool {
    (8..=2048).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_graphic() && !matches!(*b, b'"' | b'\\'))
}

#[cfg(windows)]
pub(super) fn change(provider: &str, value: Option<&str>) -> Result<()> {
    let mut name = target(provider);
    let ok = if let Some(value) = value {
        ensure!(
            valid(value.as_bytes()),
            "Нужен ключ без пробелов и переносов строки"
        );
        let mut secret = value.as_bytes().to_vec();
        let mut user: Vec<_> = "Voice Studio\0".encode_utf16().collect();
        let c = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            UserName: user.as_mut_ptr(),
            CredentialBlobSize: secret.len() as u32,
            CredentialBlob: secret.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: the name, user and credential blob remain live throughout this call.
        let result = unsafe { CredWriteW(&c, 0) };
        secret.fill(0);
        result
    } else {
        // SAFETY: name is a local null-terminated generic credential target.
        unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) }
    };
    if ok == 0 {
        bail!("Windows не смогла изменить ключ {provider}")
    }
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn read(_: &str) -> Result<String> {
    bail!("Требуется Windows")
}
#[cfg(not(windows))]
pub(super) fn change(_: &str, _: Option<&str>) -> Result<()> {
    bail!("Требуется Windows")
}

#[test]
fn no_header_injection() {
    assert!(!valid(b"test-key\r\nInjected: true"));
    assert!(valid(b"sk-test-only"));
}
