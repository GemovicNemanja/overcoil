// The process's signal dispositions, set once at launch before the core opens a connection.

import Darwin

public enum ProcessSignals {
    /// Ignores SIGPIPE for the whole process. The core links into this process as a static
    /// library and writes to the runtime's socket; a runtime that already closed its end would
    /// otherwise end the app with SIGPIPE's default action, where the write should instead fail
    /// with EPIPE and reach the core as an error it words. Setting the disposition again is
    /// harmless, so a second call changes nothing.
    public static func ignoreBrokenPipe() {
        signal(SIGPIPE, SIG_IGN)
    }
}
