//! Windows Credential Manager storage for SharePoint secrets (refresh tokens, client
//! secrets). Generic credentials hold at most 2560 bytes, and Entra refresh tokens can
//! be longer, so a value is split over `<target>#0`, `<target>#1`, ...

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::Security::Credentials::{CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};

    const CHUNK: usize = 2400;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn write_one(target: &str, blob: &[u8]) -> Result<(), String> {
        let t = wide(target);
        let user = wide("Syncdeck");
        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: t.as_ptr() as *mut u16,
            Comment: std::ptr::null_mut(),
            LastWritten: FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_ptr() as *mut u8,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: user.as_ptr() as *mut u16,
        };
        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok == 0 {
            return Err(format!("Credential Manager write failed: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn read_one(target: &str) -> Option<Vec<u8>> {
        let t = wide(target);
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        let ok = unsafe { CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) };
        if ok == 0 || p.is_null() {
            return None;
        }
        let v = unsafe {
            let c = &*p;
            std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
        };
        unsafe { CredFree(p as *const _) };
        Some(v)
    }

    fn delete_one(target: &str) -> bool {
        let t = wide(target);
        unsafe { CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) != 0 }
    }

    pub fn set(target: &str, value: &str) -> Result<(), String> {
        let bytes = value.as_bytes();
        let chunks: Vec<&[u8]> = if bytes.is_empty() { vec![&[][..]] } else { bytes.chunks(CHUNK).collect() };
        for (i, c) in chunks.iter().enumerate() {
            write_one(&format!("{target}#{i}"), c)?;
        }
        // Remove chunks left over from a longer previous value.
        let mut i = chunks.len();
        while delete_one(&format!("{target}#{i}")) {
            i += 1;
        }
        Ok(())
    }

    pub fn get(target: &str) -> Option<String> {
        let mut out = Vec::new();
        let mut i = 0;
        while let Some(part) = read_one(&format!("{target}#{i}")) {
            out.extend_from_slice(&part);
            i += 1;
        }
        (i > 0).then(|| String::from_utf8_lossy(&out).into_owned())
    }

    pub fn delete(target: &str) {
        let mut i = 0;
        while delete_one(&format!("{target}#{i}")) {
            i += 1;
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static MEM: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    pub fn set(target: &str, value: &str) -> Result<(), String> {
        MEM.lock().unwrap().get_or_insert_with(HashMap::new).insert(target.into(), value.into());
        Ok(())
    }
    pub fn get(target: &str) -> Option<String> {
        MEM.lock().unwrap().as_ref().and_then(|m| m.get(target).cloned())
    }
    pub fn delete(target: &str) {
        if let Some(m) = MEM.lock().unwrap().as_mut() {
            m.remove(target);
        }
    }
}

pub use imp::{delete, get, set};

pub fn refresh_target(profile_id: &str) -> String {
    format!("Syncdeck/SharePoint/{profile_id}/refresh-token")
}

pub fn secret_target(profile_id: &str) -> String {
    format!("Syncdeck/SharePoint/{profile_id}/client-secret")
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn roundtrip_long_value() {
        let t = format!("Syncdeck/test/{}", uuid::Uuid::new_v4().simple());
        let long: String = "x".repeat(6000) + "end";
        super::set(&t, &long).unwrap();
        assert_eq!(super::get(&t).as_deref(), Some(long.as_str()));
        super::set(&t, "short").unwrap();
        assert_eq!(super::get(&t).as_deref(), Some("short"));
        super::delete(&t);
        assert_eq!(super::get(&t), None);
    }
}
