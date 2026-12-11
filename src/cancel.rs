/// A lightweight cancellation signal checked by every stage of page processing.
#[derive(Clone, Copy)]
pub struct Cancellation<'a>(&'a dyn Fn() -> bool);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

impl<'a> Cancellation<'a> {
    pub fn new(is_cancelled: &'a dyn Fn() -> bool) -> Self {
        Self(is_cancelled)
    }

    pub const fn never() -> Self {
        Self(&|| false)
    }

    pub fn is_cancelled(self) -> bool {
        (self.0)()
    }

    pub fn check(self) -> Result<(), Cancelled> {
        if self.is_cancelled() {
            Err(Cancelled)
        } else {
            Ok(())
        }
    }
}
