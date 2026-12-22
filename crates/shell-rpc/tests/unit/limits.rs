use super::*;

impl Server {
    pub(crate) fn plain(memory_mb: Mebibytes) -> Self {
        Self {
            memory_mb,
            memory_source: MemorySource::Variable,
            idle_secs: DEFAULT_IDLE_SECS,
        }
    }
}

fn memory(text: &str) -> Result<u64, String> {
    parse_memory(Some(OsStr::new(text)), None)
        .map(|(mb, _)| mb.0)
        .map_err(|e| e.message)
}

fn server(memory_mb: u64, idle_secs: u64) -> Server {
    Server {
        memory_mb: Mebibytes(memory_mb),
        memory_source: MemorySource::Variable,
        idle_secs,
    }
}

#[test]
fn the_default_is_a_quarter_of_the_memory_between_two_and_sixteen_gib() {
    assert_eq!(
        default_memory(Some(Mebibytes(64 * 1024))),
        Mebibytes(16 * 1024)
    );
    assert_eq!(
        default_memory(Some(Mebibytes(32 * 1024))),
        Mebibytes(8 * 1024)
    );
    assert_eq!(
        default_memory(Some(Mebibytes(16 * 1024))),
        Mebibytes(4 * 1024)
    );
    assert_eq!(
        default_memory(Some(Mebibytes(4 * 1024))),
        Mebibytes(2 * 1024)
    );
    assert_eq!(default_memory(Some(Mebibytes(512))), Mebibytes(2 * 1024));
    assert_eq!(
        default_memory(Some(Mebibytes(1024 * 1024))),
        Mebibytes(16 * 1024)
    );
    assert_eq!(default_memory(None), Mebibytes(4096));
    let (mb, source) = parse_memory(None, Some(Mebibytes(32 * 1024))).unwrap();
    assert_eq!(
        (mb, source),
        (
            Mebibytes(8192),
            MemorySource::Budget(Some(Mebibytes(32 * 1024)))
        )
    );
    assert!(source.describe().contains("32768 MiB"));
}

#[test]
fn the_variable_overrides_the_default_and_says_so() {
    let (mb, source) = parse_memory(Some(OsStr::new("3000")), Some(Mebibytes(64 * 1024))).unwrap();
    assert_eq!((mb, source), (Mebibytes(3000), MemorySource::Variable));
    assert!(source.describe().contains("KOA_SESSION_MEMORY_MB"));
}

#[test]
fn the_memory_limit_has_a_floor_and_a_ceiling_when_given() {
    assert_eq!(memory("1024"), Ok(1024));
    assert!(memory("1023").unwrap_err().contains("below the 1024 MiB"));
    assert_eq!(memory("16777216"), Ok(16 * 1024 * 1024));
    let wrapping = (1u64 << 44).to_string();
    assert!(memory(&wrapping).unwrap_err().contains("above the"));
    assert!(memory("lots").unwrap_err().contains("not a number"));
}

#[test]
fn a_session_can_ask_for_less_memory_never_more() {
    let server = server(4096, 900);
    assert_eq!(
        server.grant_new(None, None).unwrap().memory_mb,
        Mebibytes(4096)
    );
    assert_eq!(
        server
            .grant_new(Some(Mebibytes(2048)), None)
            .unwrap()
            .memory_mb,
        Mebibytes(2048)
    );
    let more = server.grant_new(Some(Mebibytes(4097)), None).unwrap_err();
    assert_eq!(more.code, Code::Param);
    assert!(more.message.contains("4096"), "{}", more.message);
    assert!(
        server
            .grant_new(Some(Mebibytes(10)), None)
            .unwrap_err()
            .message
            .contains("1024")
    );
}

#[test]
fn a_fork_inherits_its_parents_memory_and_cannot_exceed_it() {
    let server = server(8192, 900);
    let parent = Granted {
        memory_mb: Mebibytes(2048),
        idle_secs: 60,
    };
    assert_eq!(
        server.grant_fork(parent, None, None).unwrap().memory_mb,
        Mebibytes(2048)
    );
    assert_eq!(
        server
            .grant_fork(parent, Some(Mebibytes(1024)), None)
            .unwrap()
            .memory_mb,
        Mebibytes(1024)
    );
    let more = server
        .grant_fork(parent, Some(Mebibytes(4096)), None)
        .unwrap_err();
    assert!(more.message.contains("2048") && more.message.contains("parent"));
}

#[test]
fn idle_time_defaults_to_fifteen_minutes_five_for_forks_and_only_shortens() {
    assert_eq!(parse_idle(None).unwrap(), 900);
    assert_eq!(parse_idle(Some(OsStr::new("60"))).unwrap(), 60);
    for bad in ["0", "-3", "soon", "", "99999999"] {
        let error = parse_idle(Some(OsStr::new(bad))).unwrap_err();
        assert!(error.message.contains("KOA_SESSION_IDLE_SECS"), "{bad}");
    }
    let long = server(4096, 900);
    let parent = long.defaults();
    assert_eq!(long.grant_new(None, None).unwrap().idle_secs, 900);
    assert_eq!(long.grant_new(None, Some(30)).unwrap().idle_secs, 30);
    assert!(
        long.grant_new(None, Some(901))
            .unwrap_err()
            .message
            .contains("900")
    );
    assert_eq!(long.grant_fork(parent, None, None).unwrap().idle_secs, 300);
    assert_eq!(
        long.grant_fork(parent, None, Some(300)).unwrap().idle_secs,
        300
    );
    assert!(long.grant_fork(parent, None, Some(301)).is_err());
    let short = server(4096, 120);
    assert_eq!(
        short
            .grant_fork(short.defaults(), None, None)
            .unwrap()
            .idle_secs,
        120
    );
    assert!(short.grant_fork(short.defaults(), None, Some(121)).is_err());
}

#[test]
fn the_session_limit_defaults_to_256_and_refuses_zero_and_text() {
    assert_eq!(parse_sessions(None).unwrap(), 256);
    assert_eq!(parse_sessions(Some(OsStr::new("3"))).unwrap(), 3);
    for bad in ["0", "-1", "many", ""] {
        let error = parse_sessions(Some(OsStr::new(bad))).unwrap_err();
        assert!(error.message.contains("KOA_MAX_SESSIONS"), "{bad}");
    }
}

#[test]
fn cgroups_are_on_unless_said_off_and_a_typo_is_refused() {
    assert!(parse_cgroups(None).unwrap());
    for on in ["on", "1", "yes"] {
        assert!(parse_cgroups(Some(OsStr::new(on))).unwrap(), "{on}");
    }
    for off in ["off", "0", "no"] {
        assert!(!parse_cgroups(Some(OsStr::new(off))).unwrap(), "{off}");
    }
    for bad in ["OFF", "false", ""] {
        let error = parse_cgroups(Some(OsStr::new(bad))).unwrap_err();
        assert!(error.message.contains("KOA_SESSION_CGROUPS"), "{bad}");
    }
}
