// Whether opening a folder now may go ahead (#974), the open counterpart of
// the close question (#906). Every open (typed, Browse, the recent folders
// menu, a drop, a folder the OS hands over, the resume at launch) asks this
// before the backend is told to open anything, so a refused open never leaves
// a half-switched session.
//
// - "running": an operation is under way. The backend runs one session command
//   at a time, so an open cannot cut a write short, but it would replace the
//   session the operation reads back from when it ends. Refused.
// - "same": the folder already open, with a plan staged. Opening it again is a
//   re-read, which Refresh refuses under a staged plan (#212); staying put
//   loses nothing, so nothing happens.
// - "ask": another folder, with a plan staged: opening it discards the plan.
// - "open": nothing to lose, open at once.
//
// Pure on purpose (no DOM, no IPC), so the unit tests drive it as it is.
export function openDecision({ running = false, staged = false, sameFolder = false } = {}) {
  if (running) return "running";
  if (!staged) return "open";
  return sameFolder ? "same" : "ask";
}
