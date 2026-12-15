// When the main window looks for a newer version. An accounting app is often left open for days,
// so one check at launch is not enough: the check repeats while the app stays open.

/** Delay before the first check, so it stays off the startup path. */
export const FIRST_CHECK_MS = 4000;
/** Time between later checks while the app stays open. */
export const RECHECK_MS = 6 * 60 * 60 * 1000;

/**
 * Whether to show `update` in the banner. A version the user answered "Later" to is not offered
 * again until the app restarts; a newer one than that is.
 */
export function shouldOffer(update, laterVersion) {
  return Boolean(update?.version) && update.version !== laterVersion;
}
