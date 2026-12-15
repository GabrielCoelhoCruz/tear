//! A failing property's panic points at the test that ran it, not into tear: the
//! `thread '…' panicked at <file>:<line>` header, and the editor and CI annotations read from
//! it, name the caller's `.check()` (or the `#[tear_pbt::test]` attribute).
//!
//! One test reads the panic hook, which is process-wide, and records only its own thread's
//! panics. The attribute property fails only when that test calls it, so as its own `cargo test`
//! case it passes and never shrinks, which would swap the hook from another thread.

use std::cell::Cell;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use std::thread;

use tear_pbt::prelude::*;
use tear_pbt::StdEnv;

thread_local! {
    static FAIL_ATTRIBUTE_PROPERTY: Cell<bool> = const { Cell::new(false) };
}

const ATTRIBUTE_LINE: u32 = line!() + 1;
#[tear_pbt::test(failure_dir = "none")]
fn attribute_property(v: u8) {
    prop_assert!(!FAIL_ATTRIBUTE_PROPERTY.get(), "v={v}");
}

/// Runs `f`, which must panic, and returns the panic's `file:line`.
fn panic_site(f: impl FnOnce()) -> String {
    let site = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&site);
    let me = thread::current().id();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if thread::current().id() != me {
            return;
        }
        if let Some(at) = info.location() {
            *seen.lock().unwrap() = Some(format!("{}:{}", at.file(), at.line()));
        }
    }));
    let outcome = panic::catch_unwind(AssertUnwindSafe(f));
    panic::set_hook(previous);
    assert!(outcome.is_err(), "the property should fail");
    let site = site.lock().unwrap().take();
    site.expect("the panic should have a location")
}

#[test]
fn failing_properties_panic_at_the_caller() {
    let here = |line: u32| format!("{}:{line}", file!());

    let check = panic_site(|| {
        property(gen::constant(0u8), |_cx, _v| prop_assert!(false))
            .failure_dir("none")
            .runs(1)
            .check();
    });
    assert_eq!(check, here(line!() - 2), "property(..).check()");

    let check_in = panic_site(|| {
        property(gen::constant(0u8), |_cx, _v| prop_assert!(false))
            .failure_dir("none")
            .runs(1)
            .check_in(&mut StdEnv::default());
    });
    assert_eq!(check_in, here(line!() - 2), "property(..).check_in(env)");

    let async_check = panic_site(|| {
        property_async(gen::constant(0u8), |_cx, _v| async { prop_assert!(false) })
            .failure_dir("none")
            .runs(1)
            .check();
    });
    assert_eq!(async_check, here(line!() - 2), "property_async(..).check()");

    let async_check_in = panic_site(|| {
        property_async(gen::constant(0u8), |_cx, _v| async { prop_assert!(false) })
            .failure_dir("none")
            .runs(1)
            .check_in(&mut StdEnv::default());
    });
    assert_eq!(
        async_check_in,
        here(line!() - 4),
        "property_async(..).check_in(env)"
    );

    FAIL_ATTRIBUTE_PROPERTY.set(true);
    let attribute = panic_site(attribute_property);
    FAIL_ATTRIBUTE_PROPERTY.set(false);
    assert_eq!(attribute, here(ATTRIBUTE_LINE), "#[tear_pbt::test]");
}
