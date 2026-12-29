use crate::dpapi::wipe;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ops::Deref;

pub(crate) trait Wipe {
    fn wipe(&mut self);
}

// Own the allocation across worker handoffs, including failed sends and dropped results.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Sensitive<T: Wipe>(pub T);

impl<T: Wipe> Drop for Sensitive<T> {
    fn drop(&mut self) {
        self.0.wipe();
    }
}

impl<T: Wipe> Deref for Sensitive<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Wipe> std::fmt::Debug for Sensitive<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

impl Wipe for String {
    fn wipe(&mut self) {
        wipe(&mut std::mem::take(self).into_bytes());
    }
}

impl Wipe for Vec<u8> {
    fn wipe(&mut self) {
        wipe(self);
    }
}

impl Wipe for Vec<u16> {
    fn wipe(&mut self) {
        for unit in self {
            unsafe { std::ptr::write_volatile(unit, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

impl Wipe for Box<[u8; 32]> {
    fn wipe(&mut self) {
        wipe(self.as_mut());
    }
}

impl Wipe for Value {
    fn wipe(&mut self) {
        match self {
            Value::String(s) => s.wipe(),
            Value::Array(values) => values.iter_mut().for_each(Wipe::wipe),
            Value::Object(map) => map.values_mut().for_each(Wipe::wipe),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clears_nested_values_and_buffers() {
        let mut data = serde_json::json!({"password":"test","history":[{"password":"old"}]});
        data.wipe();
        assert_eq!(data, serde_json::json!({"password":"","history":[{"password":""}]}));
        let mut key = Box::new([42u8; 32]);
        key.wipe();
        assert_eq!(*key, [0; 32]);
        let mut wide = vec![123u16, 456];
        wide.wipe();
        assert_eq!(wide, [0, 0]);
        assert_eq!(format!("{:?}", Sensitive(String::from("test"))), "[redacted]");
    }
}
