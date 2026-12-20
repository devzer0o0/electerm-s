//! One local device-owner decision for the signed client. The login Keychain
//! still enforces its own ACL on every item. No password or private key cache.
use security_framework::{os::macos::keychain::SecKeychain, passwords};
use std::sync::Mutex;

const SERVICE: &str = "org.electerm.s.native.authorization";
const ACCOUNT: &str = "device-owner-v1";
const GRANT: &[u8] = b"approved";
const MISSING: i32 = -25300;
const LOCKED: &str = "无法访问钥匙串。请检查登录钥匙串是否已解锁及应用签名";
const DENIED: &str = "未授权访问连接凭据。重启应用后可重新授权";
static ACCESS: Mutex<Access> = Mutex::new(Access::New);

unsafe extern "C" {
    fn electerm_authorize() -> i32;
}

#[derive(Clone, Copy)]
enum Access {
    New,
    Granted,
    Denied(&'static str),
}
impl Access {
    fn ensure(
        &mut self,
        remembered: impl FnOnce() -> Result<bool, &'static str>,
        confirm: impl FnOnce() -> Result<(), &'static str>,
        save: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        match self {
            Self::Granted => return Ok(()),
            Self::Denied(e) => return Err(e),
            Self::New => {}
        }
        let result = (|| {
            if !remembered()? {
                confirm()?;
                save()?;
            }
            Ok(())
        })();
        *self = match result {
            Ok(()) => Self::Granted,
            Err(e) => Self::Denied(e),
        };
        result
    }
}

fn remembered() -> Result<bool, &'static str> {
    match passwords::get_generic_password(SERVICE, ACCOUNT) {
        Ok(v) if v == GRANT => Ok(true),
        Err(e) if e.code() == MISSING => Ok(false),
        _ => Err(LOCKED),
    }
}

// Serialize the scoped, process-wide Keychain UI setting. A denied or locked
// item returns an error, never an empty password or another series of dialogs.
fn access<T>(f: impl FnOnce() -> security_framework::base::Result<T>) -> Result<Option<T>, String> {
    if std::env::var_os("ELECTERM_S_DATA_DIR").is_some() {
        return Err("隔离模式不访问钥匙串".into());
    }
    let mut access = ACCESS.lock().map_err(|_| LOCKED)?;
    let _quiet = SecKeychain::disable_user_interaction().map_err(|_| LOCKED)?;
    access.ensure(
        remembered,
        || {
            // SAFETY: synchronous native bridge, no pointers cross the FFI boundary.
            match unsafe { electerm_authorize() } {
                1 => Ok(()),
                0 => Err(DENIED),
                _ => Err("系统验证不可用，请检查 Mac 登录设置"),
            }
        },
        || {
            passwords::set_generic_password(SERVICE, ACCOUNT, GRANT).map_err(|_| LOCKED)?;
            remembered()?.then_some(()).ok_or(LOCKED)
        },
    )?;
    match f() {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.code() == MISSING => Ok(None),
        Err(e) => Err(format!("{LOCKED}（{}）", e.code())),
    }
}

pub fn read(service: &str, id: &str) -> Result<Option<Vec<u8>>, String> {
    access(|| passwords::get_generic_password(service, id))
}
pub fn write(service: &str, id: &str, data: &[u8]) -> Result<(), String> {
    access(|| passwords::set_generic_password(service, id, data))?.ok_or_else(|| LOCKED.into())
}
pub fn remove(service: &str, id: &str) -> Result<(), String> {
    match access(|| delete_item(service, id))? {
        Some(false) => Err("未能删除钥匙串记录".into()),
        _ => Ok(()),
    }
}

// On the login Keychain a broad SecItemDelete can fail with errSecInvalidOwnerEdit
// after rebuilding. Delete the exact item and verify the result since the
// security-framework binding for SecKeychainItem::delete returns no status.
pub(crate) fn delete_item(service: &str, id: &str) -> security_framework::base::Result<bool> {
    use security_framework::os::macos::passwords::find_generic_password;
    let (_, item) = find_generic_password(None, service, id)?;
    item.delete();
    match find_generic_password(None, service, id) {
        Err(e) if e.code() == MISSING => Ok(true),
        Err(e) => Err(e),
        Ok(_) => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_grant_covers_batch_reconnect_and_restart() {
        let mut state = Access::New;
        let mut confirmations = 0;
        let mut saved = false;
        for _ in 0..66 {
            let previous = saved;
            state
                .ensure(
                    || Ok(previous),
                    || {
                        confirmations += 1;
                        Ok(())
                    },
                    || {
                        saved = true;
                        Ok(())
                    },
                )
                .unwrap();
        }
        assert_eq!(confirmations, 1);
        Access::New
            .ensure(|| Ok(saved), || panic!(), || panic!())
            .unwrap();
    }

    #[test]
    fn cancellation_is_sticky_and_locked_keychain_cannot_grant_access() {
        let mut state = Access::New;
        assert_eq!(
            state.ensure(|| Ok(false), || Err(DENIED), || panic!()),
            Err(DENIED)
        );
        assert_eq!(
            state.ensure(|| panic!(), || panic!(), || panic!()),
            Err(DENIED)
        );
        assert_eq!(
            Access::New.ensure(|| Err(LOCKED), || panic!(), || panic!()),
            Err(LOCKED)
        );
        assert_eq!(
            Access::New.ensure(|| Ok(false), || Ok(()), || Err(LOCKED)),
            Err(LOCKED)
        );
    }
}
