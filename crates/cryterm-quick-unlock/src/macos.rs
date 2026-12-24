use std::{
    ffi::{CStr, CString, c_char, c_void},
    sync::OnceLock,
};

use zeroize::Zeroizing;

use crate::{Availability, QuickUnlockError};

/// What the functions of the bridge return, see `bridge.swift`.
const OK: i32 = 0;
const CANCELLED: i32 = 1;
const INVALIDATED: i32 = 2;
const UNAVAILABLE: i32 = 3;
const NOT_SET_UP: i32 = 4;

/// More than an envelope and a reason ever take.
const ENVELOPE_CAPACITY: usize = 4096;
const REASON_CAPACITY: usize = 512;

unsafe extern "C" {
    fn cryterm_quick_unlock_availability() -> i32;
    fn cryterm_quick_unlock_seal(
        key: *const u8,
        envelope: *mut u8,
        capacity: isize,
        length: *mut isize,
        failure: *mut c_char,
    ) -> i32;
    fn cryterm_quick_unlock_question() -> *mut c_void;
    fn cryterm_quick_unlock_withdraw(question: *mut c_void);
    fn cryterm_quick_unlock_release(question: *mut c_void);
    fn cryterm_quick_unlock_open(
        question: *mut c_void,
        envelope: *const u8,
        length: isize,
        reason: *const c_char,
        key: *mut u8,
        failure: *mut c_char,
    ) -> i32;
}

pub fn availability() -> Availability {
    // SAFETY: the function takes nothing and may be called from any thread.
    match unsafe { cryterm_quick_unlock_availability() } {
        OK => Availability::Available,
        NOT_SET_UP => Availability::NotSetUp,
        _ => Availability::Unavailable,
    }
}

pub fn seal(key: &[u8; 32]) -> Result<Vec<u8>, QuickUnlockError> {
    let mut envelope = vec![0; ENVELOPE_CAPACITY];
    let mut length = 0;
    call(|failure| {
        // SAFETY: the bridge reads 32 bytes of the key, writes at most as many
        // bytes to the envelope as stated, and keeps no pointer.
        unsafe {
            cryterm_quick_unlock_seal(
                key.as_ptr(),
                envelope.as_mut_ptr(),
                envelope.len() as isize,
                &mut length,
                failure,
            )
        }
    })?;
    envelope.truncate(length as usize);
    Ok(envelope)
}

/// The context is made where it is first needed, because that may take as long as any
/// other call of the system.
#[derive(Default)]
pub struct Question(OnceLock<LaContext>);

/// An `LAContext` that the bridge has made.
struct LaContext(*mut c_void);

// SAFETY: the context belongs to no thread. It is made to be invalidated while another
// thread waits for its dialog.
unsafe impl Send for LaContext {}
// SAFETY: the same.
unsafe impl Sync for LaContext {}

impl LaContext {
    fn new() -> Self {
        // SAFETY: the function takes nothing and may be called from any thread.
        Self(unsafe { cryterm_quick_unlock_question() })
    }
}

impl Drop for LaContext {
    fn drop(&mut self) {
        // SAFETY: the context is released only here, and nobody can use it any more.
        unsafe { cryterm_quick_unlock_release(self.0) }
    }
}

impl Question {
    pub fn open(
        &self,
        envelope: &[u8],
        reason: &str,
    ) -> Result<Zeroizing<[u8; 32]>, QuickUnlockError> {
        let reason = CString::new(reason).expect("the reason has no zero byte");
        let mut key = Zeroizing::new([0; 32]);
        let context = self.0.get_or_init(LaContext::new);
        call(|failure| {
            // SAFETY: the context is there until `self` is dropped. The bridge reads
            // as many bytes of the envelope as stated and the reason up to its zero
            // byte, writes 32 bytes to the key, and keeps no pointer.
            unsafe {
                cryterm_quick_unlock_open(
                    context.0,
                    envelope.as_ptr(),
                    envelope.len() as isize,
                    reason.as_ptr(),
                    key.as_mut_ptr(),
                    failure,
                )
            }
        })?;
        Ok(key)
    }

    pub fn withdraw(&self) {
        let context = self.0.get_or_init(LaContext::new);
        // SAFETY: the context is there until `self` is dropped.
        unsafe { cryterm_quick_unlock_withdraw(context.0) }
    }
}

/// Calls a function of the bridge with room for the reason of a failure.
fn call(function: impl FnOnce(*mut c_char) -> i32) -> Result<(), QuickUnlockError> {
    let mut failure = [0u8; REASON_CAPACITY];
    match function(failure.as_mut_ptr().cast()) {
        OK => Ok(()),
        CANCELLED => Err(QuickUnlockError::Cancelled),
        INVALIDATED => Err(QuickUnlockError::Invalidated),
        UNAVAILABLE | NOT_SET_UP => Err(QuickUnlockError::Unavailable),
        _ => {
            let reason = CStr::from_bytes_until_nul(&failure).unwrap_or_default();
            Err(QuickUnlockError::Failed(
                reason.to_string_lossy().into_owned(),
            ))
        }
    }
}
