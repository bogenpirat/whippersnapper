//! Token queries (elevation, integrity, user SID) and the security
//! descriptor for the shared sections.

use core::ffi::c_void;
use core::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenElevation, TokenIntegrityLevel,
    TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::util::{from_wide, wide};

struct Token(HANDLE);

impl Token {
    fn open(process: HANDLE) -> Option<Token> {
        let mut h = null_mut();
        (unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut h) } != 0).then_some(Token(h))
    }

    fn info(&self, class: i32) -> Option<Vec<u64>> {
        let mut len = 0u32;
        unsafe { GetTokenInformation(self.0, class, null_mut(), 0, &mut len) };
        if len == 0 {
            return None;
        }
        // u64 storage keeps the buffer suitably aligned for the structs.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let ok = unsafe { GetTokenInformation(self.0, class, buf.as_mut_ptr() as *mut c_void, len, &mut len) };
        (ok != 0).then_some(buf)
    }
}

impl Drop for Token {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// True when this process runs with an elevated (administrator) token.
pub fn is_elevated() -> bool {
    let Some(t) = Token::open(unsafe { GetCurrentProcess() }) else { return false };
    t.info(TokenElevation)
        .map(|b| unsafe { (*(b.as_ptr() as *const TOKEN_ELEVATION)).TokenIsElevated != 0 })
        .unwrap_or(false)
}

/// Mandatory integrity RID of a process (0x2000 medium, 0x3000 high, ...).
pub fn integrity_of(process: HANDLE) -> Option<u32> {
    let t = Token::open(process)?;
    let buf = t.info(TokenIntegrityLevel)?;
    unsafe {
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 {
            return None;
        }
        Some(*GetSidSubAuthority(sid, count as u32 - 1))
    }
}

pub fn own_integrity() -> u32 {
    integrity_of(unsafe { GetCurrentProcess() }).unwrap_or(0x2000)
}

/// The current user's SID as a string, e.g. `S-1-5-21-...`.
pub fn user_sid_string() -> Option<String> {
    let t = Token::open(unsafe { GetCurrentProcess() })?;
    let buf = t.info(TokenUser)?;
    unsafe {
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut s) == 0 {
            return None;
        }
        let len = (0..).take_while(|&i| *s.add(i) != 0).count();
        let out = from_wide(std::slice::from_raw_parts(s, len));
        LocalFree(s as *mut c_void);
        Some(out)
    }
}

/// A self-relative security descriptor allocated by the system.
pub struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl SecurityDescriptor {
    pub fn from_sddl(sddl: &str) -> Option<SecurityDescriptor> {
        let mut sd = null_mut();
        let w = wide(sddl);
        let ok = unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w.as_ptr(), SDDL_REVISION_1, &mut sd, null_mut()) };
        (ok != 0).then_some(SecurityDescriptor(sd))
    }

    /// Descriptor for the shared sections: full access for SYSTEM,
    /// Administrators and the current user; read access for AppContainers;
    /// low integrity label so medium-integrity processes can open it even
    /// when this app runs elevated.
    pub fn for_sections() -> Option<SecurityDescriptor> {
        let user = user_sid_string()?;
        let sddl = format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{user})(A;;GR;;;AC)S:(ML;;NW;;;LW)");
        SecurityDescriptor::from_sddl(&sddl)
    }

    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.0, bInheritHandle: 0 }
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}
