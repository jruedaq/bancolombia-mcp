//! Asks the customer to approve something with Touch ID or, without it, with the
//! password of their Mac.

use std::sync::mpsc;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};

/// Waits until the customer approves or declines. macOS shows `action` after
/// "bcol is trying to".
pub fn ask(action: &str) -> bool {
    let (sender, answer) = mpsc::channel();
    let reply = RcBlock::new(move |approved: Bool, _: *mut NSError| {
        // Only fails if nobody is waiting anymore.
        let _ = sender.send(approved.as_bool());
    });
    // SAFETY: `reply` can run in any thread, because it only owns a sender. It
    // ignores the error, which is the only pointer it gets.
    let _context = unsafe {
        let context = LAContext::new();
        context.evaluatePolicy_localizedReason_reply(
            LAPolicy::DeviceOwnerAuthentication,
            &NSString::from_str(action),
            &reply,
        );
        // It must outlive the question: macOS cancels it otherwise.
        context
    };
    answer.recv().unwrap_or(false)
}
