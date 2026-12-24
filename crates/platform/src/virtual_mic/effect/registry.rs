// SPDX-License-Identifier: Apache-2.0
//! The registry, with the values as bytes.

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, HANDLE, HLOCAL, LUID,
    LocalFree, WIN32_ERROR,
};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_REGISTRY_KEY,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES,
    LookupPrivilegeValueW, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SE_BACKUP_NAME,
    SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, Owned, PWSTR, Result};

use crate::virtual_mic::chain::{Fx, Value, diff};

/// A key under `HKEY_LOCAL_MACHINE`.
pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and is closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// `None` where there is nothing.
fn found<T>(status: WIN32_ERROR, value: T) -> Result<Option<T>> {
    if status == ERROR_FILE_NOT_FOUND { Ok(None) } else { status.ok().map(|()| Some(value)) }
}

impl Key {
    pub fn read(path: &str) -> Result<Option<Self>> {
        Self::open(path, KEY_READ)
    }

    fn open(path: &str, access: REG_SAM_FLAGS) -> Result<Option<Self>> {
        let mut key = HKEY::default();
        // SAFETY: the path lives through the call, the handle goes to an owner at once.
        let status =
            unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(path), None, access, &mut key) };
        found(status, ()).map(|found| found.map(|()| Self(key)))
    }

    pub fn create(path: &str) -> Result<Self> {
        Self::make(path, REG_OPTION_NON_VOLATILE)
    }

    fn make(path: &str, options: REG_OPEN_CREATE_OPTIONS) -> Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: as in `open`.
        unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                &HSTRING::from(path),
                None,
                None,
                options,
                KEY_READ | KEY_WRITE,
                None,
                &mut key,
                None,
            )
        }
        .ok()?;
        Ok(Self(key))
    }

    /// The effects of a microphone. An administrator may change the values there and nothing
    /// else, so ask for no more than that. Where even that is not given, use the right to
    /// restore a backup. Owner and rights of the key stay as they are.
    pub fn change(path: &str) -> Result<Self> {
        match Self::open(path, KEY_QUERY_VALUE | KEY_SET_VALUE) {
            Ok(Some(key)) => Ok(key),
            Ok(None) => as_backup(|| Self::make(path, REG_OPTION_BACKUP_RESTORE)),
            Err(error) if error == ERROR_ACCESS_DENIED.into() => {
                as_backup(|| Self::make(path, REG_OPTION_BACKUP_RESTORE))
            }
            Err(error) => Err(error),
        }
    }

    pub fn get(&self, name: &str) -> Result<Option<Value>> {
        let name = HSTRING::from(name);
        let mut kind = REG_VALUE_TYPE::default();
        let mut bytes = Vec::new();
        loop {
            let mut size = bytes.len() as u32;
            let data = (!bytes.is_empty()).then_some(bytes.as_mut_ptr());
            // SAFETY: the buffer is as long as `size` says.
            let status =
                unsafe { RegQueryValueExW(self.0, &name, None, Some(&mut kind), data, Some(&mut size)) };
            if status == ERROR_MORE_DATA || (status.is_ok() && data.is_none() && size > 0) {
                bytes.resize(size as usize, 0);
                continue;
            }
            bytes.truncate(size as usize);
            return found(status, Value { kind: kind.0, bytes });
        }
    }

    pub fn text(&self, name: &str) -> Option<String> {
        self.get(name).ok()??.strings().into_iter().next()
    }

    pub fn number(&self, name: &str) -> Option<u32> {
        self.get(name).ok()??.as_number()
    }

    pub fn set(&self, name: &str, value: Option<&Value>) -> Result<()> {
        let name = HSTRING::from(name);
        // SAFETY: the slices live through the calls.
        let status = unsafe {
            match value {
                Some(value) => {
                    RegSetValueExW(self.0, &name, None, REG_VALUE_TYPE(value.kind), Some(&value.bytes))
                }
                None => RegDeleteValueW(self.0, &name),
            }
        };
        found(status, ()).map(|_| ())
    }

    /// A few values at once.
    pub fn some<const N: usize>(&self, names: &[&str; N]) -> Result<[Option<Value>; N]> {
        let mut values = [const { None }; N];
        for (value, name) in values.iter_mut().zip(names) {
            *value = self.get(name)?;
        }
        Ok(values)
    }

    pub fn set_some<const N: usize>(&self, names: &[&str; N], values: &[Option<Value>; N]) -> Result<()> {
        names.iter().zip(values).try_for_each(|(name, value)| self.set(name, value.as_ref()))
    }

    /// All values, in the order of the registry.
    pub fn values(&self) -> Result<Fx> {
        let mut all = Vec::new();
        for index in 0.. {
            // The longest name the registry takes.
            let mut name = [0u16; 16384];
            let mut length = name.len() as u32;
            // SAFETY: the buffer is as long as `length` says.
            let status = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            status.ok()?;
            let name = String::from_utf16_lossy(&name[..length as usize]);
            if let Some(value) = self.get(&name)? {
                all.push((name, value));
            }
        }
        Ok(Fx(all))
    }

    pub fn keys(&self) -> Result<Vec<String>> {
        let mut all = Vec::new();
        for index in 0.. {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            // SAFETY: the buffer is as long as `length` says.
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            status.ok()?;
            all.push(String::from_utf16_lossy(&name[..length as usize]));
        }
        Ok(all)
    }

    pub fn flush(&self) -> Result<()> {
        // SAFETY: the handle is open.
        unsafe { RegFlushKey(self.0) }.ok()
    }

    /// Makes `from`, which stands there, into `to`.
    pub fn turn(&self, from: &Fx, to: &Fx) -> Result<()> {
        diff(from, to).iter().try_for_each(|change| self.set(&change.name, change.after.as_ref()))
    }

    /// Owner, group and rights, in the letters of Windows.
    pub fn rights(&self) -> Result<String> {
        let what = OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let mut text = PWSTR::null();
        // SAFETY: Windows allocates the descriptor and the text, `Owned` frees them.
        unsafe {
            GetSecurityInfo(
                HANDLE(self.0.0),
                SE_REGISTRY_KEY,
                what,
                None,
                None,
                None,
                None,
                Some(&mut descriptor),
            )
            .ok()?;
            let _descriptor = Owned::new(HLOCAL(descriptor.0));
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                what,
                &mut text,
                None,
            )?;
            let copy = text.to_string();
            LocalFree(Some(HLOCAL(text.0.cast())));
            Ok(copy?)
        }
    }
}

/// Removes a key with all that is in it. It is fine if there is none.
pub fn delete(path: &str) -> Result<()> {
    // SAFETY: the path lives through the call.
    let status = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, &HSTRING::from(path)) };
    found(status, ()).map(|_| ())
}

/// Runs `work` with the rights to back up and to restore. An administrator has them, asleep.
fn as_backup<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    let names = [SE_BACKUP_NAME, SE_RESTORE_NAME];
    // SAFETY: the structures live through the calls, `Owned` closes the token.
    let switch = |on: bool| unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token)?;
        let token = Owned::new(token);
        for name in names {
            let mut luid = LUID::default();
            LookupPrivilegeValueW(None, name, &mut luid)?;
            let attributes = if on { SE_PRIVILEGE_ENABLED } else { Default::default() };
            let new = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: attributes }],
            };
            AdjustTokenPrivileges(*token, false, Some(&new), 0, None, None)?;
        }
        Ok::<(), windows::core::Error>(())
    };
    switch(true)?;
    let result = work();
    let _ = switch(false);
    result
}
