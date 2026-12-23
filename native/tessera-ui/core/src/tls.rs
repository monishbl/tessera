//! HTTPS's crypto for the whole program: rustls on ring (ureq 3.6 moved its
//! own default to aws-lc, a CMake and C build on every computer that builds
//! an update). ureq takes the process's default, and panics without one.

/// ring as rustls' default, once (main does it first thing; the clients that
/// use HTTPS ask again, for the tests)
pub fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn there_is_a_default() {
        super::init();
        super::init();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }
}
