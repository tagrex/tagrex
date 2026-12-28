// What the user's answer about a waiting pair does to the pairs of a release card.
//
// No imports, so the unit tests load it as it is.

// Settles the waiting pair of track `i`. `state.match` has the pairs, and
// `state.waits` maps a track to the question about the file on it.
//   keep    the pair stays as it is
//   unpair  the file takes no track and keeps its tags
//   length / title / number   a pair whose length and title (or number)
//           disagree goes to the track that one points to; a file already there
//           takes the track this one leaves, and waits in turn unless that is
//           exactly its own other choice
export function answerPair(state, i, how) {
  const { match } = state;
  const wait = state.waits.get(i);
  if (how === "keep") {
    state.waits.delete(i);
    // A swap is one question about two files: keeping one keeps both.
    if (wait.partner) {
      for (const [k, w] of state.waits) if (w.path === wait.partner && w.partner === wait.path) state.waits.delete(k);
    }
  } else if (how === "unpair") {
    state.waits.delete(i);
    match.pairs = match.pairs.filter((p) => p.track !== i);
    match.unmatched.push(wait.path);
  } else {
    const target = { length: wait.byLength, title: wait.byTitle, number: wait.byNumber }[how];
    state.waits.delete(i);
    if (target !== i && target != null) {
      const mine = match.pairs.find((p) => p.track === i);
      const other = match.pairs.find((p) => p.track === target);
      mine.track = target;
      if (other) {
        other.track = i;
        const theirs = state.waits.get(target);
        state.waits.delete(target);
        // The number of the other file. A file that was moved keeps it: when
        // the numbers of three files cross in a ring, the second answer brings
        // the third file to its own track (#1069).
        const number = theirs?.byNumber ?? theirs?.ownNumber ?? null;
        // The other file was asked the mirror question (a swap, or two pairs
        // whose length and title, or length and number, cross): this answer
        // settles it too.
        const settled =
          (theirs?.basis === "disagree" && (theirs.byLength === i || theirs.byTitle === i)) ||
          (how === "number" && number === i);
        if (!settled) {
          state.waits.set(i, { path: other.path, basis: "moved", byLength: null, byTitle: null, byNumber: null, ownNumber: number, partner: null });
        }
      }
    } else if (wait.partner) {
      // The file stays; so does its partner in the swap, unless another answer
      // has moved the partner and it waits for that now (#1066).
      for (const [k, w] of state.waits) if (w.path === wait.partner && w.partner === wait.path) state.waits.delete(k);
    }
  }
}
