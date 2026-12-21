//! Cooperative cancellation for native blocking I/O. Only the owner holds a
//! strong reference. A request must never keep a host or a media entry alive.
use std::cell::OnceCell;
use std::io::{self, Read};
use std::sync::{Arc, Weak};

#[derive(Default)]
pub(crate) struct Lifetime(OnceCell<Arc<()>>);

impl Lifetime {
    pub fn token(&self) -> Token {
        Token(Arc::downgrade(self.0.get_or_init(Default::default)))
    }
}

#[derive(Clone)]
pub(crate) struct Token(Weak<()>);

impl Token {
    pub fn cancelled(&self) -> bool {
        self.0.strong_count() == 0
    }

    pub fn reader<R: Read + 'static>(&self, inner: R) -> impl Read + '_ {
        struct Cancellable<'a, R>(&'a Token, R);
        impl<R: Read> Read for Cancellable<'_, R> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.0.cancelled() {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "owner dropped",
                    ));
                }
                self.1.read(buf)
            }
        }
        Cancellable(self, inner)
    }
}
