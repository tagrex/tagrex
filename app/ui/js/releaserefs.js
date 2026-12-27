// A release's tracks as the backend's pairing and alignment take them.
// No imports, so the unit tests load it as it is.

function releaseTrackRefs(release) {
  return release.tracks.map((t) => ({
    position: t.position,
    // The pairing goes disc by disc (#1060); without this a set of two discs
    // counts as one, and the folders and disc tags of the files say nothing.
    disc: t.disc ?? null,
    artist: t.artist || release.artist,
    title: t.title,
    duration_secs: t.duration_secs ?? null,
    isrc: t.isrc ?? null,
  }));
}

export { releaseTrackRefs };
