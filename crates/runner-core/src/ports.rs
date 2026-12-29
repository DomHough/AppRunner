use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::Duration;

/// Probing binds the port for a moment, so probes at the same time would see each other.
static PROBE: Mutex<()> = Mutex::new(());

/// True when nothing is listening on the port. A process launched during a probe holds a copy of the
/// probe's socket until it has started, which looks like a listener. So look again before calling a
/// port taken: a real listener is still there.
pub fn is_free(port: u16) -> bool {
    let _probe = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    (0..3).any(|look| {
        if look > 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
        looks_free(port)
    })
}

/// Binding `0.0.0.0` alone misses servers on loopback only (Vite listens on `::1`), so those are
/// probed too.
fn looks_free(port: u16) -> bool {
    let loopback = [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()];
    let taken = loopback.into_iter().any(|ip| {
        TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(200)).is_ok()
    });
    !taken && TcpListener::bind(("0.0.0.0", port)).is_ok()
}

/// First free port at or after `start`, scanning up to 200 ports.
pub fn find_free(start: u16) -> Option<u16> {
    (start.max(1)..=start.max(1).saturating_add(199)).find(|p| is_free(*p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_busy_port() {
        let l = TcpListener::bind(("0.0.0.0", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(!is_free(port));
        assert_ne!(find_free(port), Some(port));
    }

    #[test]
    fn simultaneous_probes_do_not_see_each_other() {
        let port = find_free(47_300).unwrap();
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|s| {
            let probes: Vec<_> = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        (0..5).all(|_| is_free(port))
                    })
                })
                .collect();
            for probe in probes {
                assert!(probe.join().unwrap());
            }
        });
    }

    #[test]
    fn detects_ipv6_loopback_only_server() {
        let Ok(l) = TcpListener::bind(("::1", 0)) else {
            return;
        };
        assert!(!is_free(l.local_addr().unwrap().port()));
    }
}
