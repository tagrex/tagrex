// Whether closing the window now would lose something (#906): a plan staged in
// the preview, or an operation still running.
//
// The backend holds a close of the main window (and the macOS Quit item) only
// while this says so, and then asks the window what to do. It has to know
// before the close comes, so every change is sent as it happens, and only when
// the overall answer changes. Nothing sent means nothing held: a frontend that
// never gets this far closes exactly as it always did.
//
// Pure on purpose (no DOM, no IPC): the sender is connected by app.js, and the
// unit tests drive it without either.

export function createCloseGuard() {
  const reasons = new Set();
  let send = null;
  let sent = false;

  function push() {
    const want = reasons.size > 0;
    if (!send || want === sent) return;
    sent = want;
    Promise.resolve(send(want)).catch(() => {
      // Not delivered: try again on the next change rather than believe it.
      sent = !want;
    });
  }

  return {
    /// `reason` is "plan" or "activity"; `on` whether it holds now.
    set(reason, on) {
      if (on) reasons.add(reason);
      else reasons.delete(reason);
      push();
    },
    has(reason) {
      return reasons.has(reason);
    },
    /// Starts sending; the state so far goes at once if there is any.
    connect(sender) {
      send = sender;
      push();
    },
  };
}

export const closeGuard = createCloseGuard();
