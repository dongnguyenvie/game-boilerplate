/// Logs every panic (a room panic is caught by its shard; anything else is a bug) and keeps the
/// previous hook (Sentry's) after it. Never aborts: the game profile unwinds.
pub fn install() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic");
        let at = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()));
        tracing::error!(thread = thread.name().unwrap_or("?"), panic = msg, at = ?at, "panic");
        prev(info);
    }));
}
