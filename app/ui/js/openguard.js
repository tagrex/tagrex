// Whether opening a folder now may go ahead (#974), the open counterpart of
// the close question (#906). Every open (typed, Browse, the recent folders
// menu, a drop, a folder the OS hands over, the resume at launch) asks this
// before the backend is told to open anything, so a refused open never leaves
// a half-switched session.
//
// - "stop": a folder is being read (an open, a re-read, the resume at launch)
//   and another one is asked for (#975). Asked whether to stop reading and open
//   it; stopping a listing loses nothing, it keeps what it read.
// - "reading": the folder being read is asked for again. Nothing happens.
// - "running": any other operation is under way. The backend runs one session
//   command at a time, so an open cannot cut a write short, but it would
//   replace the session the operation reads back from when it ends. Refused:
//   stopping a write part-way is not something to offer from an open.
// - "same": the folder already open, with a plan staged. Opening it again is a
//   re-read, which Refresh refuses under a staged plan (#212); staying put
//   loses nothing, so nothing happens.
// - "ask": another folder, with a plan staged: opening it discards the plan.
// - "open": nothing to lose, open at once.
//
// Pure on purpose (no DOM, no IPC), so the unit tests drive it as it is.
export function openDecision({ running = false, listing = false, staged = false, sameFolder = false } = {}) {
  if (listing) return sameFolder ? "reading" : "stop";
  if (running) return "running";
  if (!staged) return "open";
  return sameFolder ? "same" : "ask";
}
