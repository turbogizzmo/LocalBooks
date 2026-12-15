import { useEffect, useRef, useState } from 'react';
import { getVersion } from '@tauri-apps/api/app';
import { check } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import Notice from './Notice.jsx';
import { api, errorText } from '../lib/api.js';
import { askConfirm } from '../lib/dialogs.jsx';
import { FIRST_CHECK_MS, RECHECK_MS, shouldOffer } from '../lib/updateCheck.js';

const RELEASES_URL = 'https://github.com/turbogizzmo/LocalBooks/releases';
const AUTO_KEY = 'localbooks.autoUpdateCheck';

// Checking automatically is a per-computer choice, so it lives in this computer's storage rather
// than the company file. Storage can be unavailable; the default (on) applies then.
export function autoCheckEnabled() {
  try {
    return localStorage.getItem(AUTO_KEY) !== 'off';
  } catch {
    return true;
  }
}
function setAutoCheck(on) {
  try {
    localStorage.setItem(AUTO_KEY, on ? 'on' : 'off');
  } catch {
    // ignore: the setting just won't persist
  }
}

/**
 * Downloads and installs `update`, then restarts. The download's signature is verified against the
 * public key built into Tillhouse; an unsigned or tampered download is refused. A company file that
 * needs upgrading is copied to the backups folder the first time the new version opens it.
 */
async function install(update, onProgress) {
  let total = 0;
  let received = 0;
  await update.downloadAndInstall((event) => {
    if (event.event === 'Started') total = event.data.contentLength ?? 0;
    if (event.event === 'Progress') {
      received += event.data.chunkLength;
      onProgress(total ? Math.min(99, Math.round((received / total) * 100)) : null);
    }
    if (event.event === 'Finished') onProgress(100);
  });
  await relaunch();
}

export function ReleaseNotes({ update }) {
  if (!update.body) return null;
  return (
    <details className="mt-1 text-xs">
      <summary className="cursor-pointer text-qb-info">What’s new in {update.version}</summary>
      <pre className="mt-1 max-h-[200px] overflow-auto whitespace-pre-wrap rounded-xs border border-qb-border bg-white p-2 font-sans scrollbar-thin">{update.body}</pre>
    </details>
  );
}

export function InstallButton({ update, onError }) {
  const [progress, setProgress] = useState(undefined);
  const busy = progress !== undefined;
  const run = async () => {
    setProgress(null);
    try {
      await install(update, setProgress);
    } catch (err) {
      setProgress(undefined);
      onError(errorText(err));
    }
  };
  return (
    <button type="button" className="qb-btn qb-btn-primary h-row-lg px-3" disabled={busy} onClick={run}>
      {busy ? (progress === null ? 'Downloading…' : progress === 100 ? 'Restarting…' : `Downloading… ${progress}%`) : 'Install and restart'}
    </button>
  );
}

/**
 * Shown above every screen when a newer version is available. Checked shortly after launch and
 * again every few hours, so a copy left open for days still hears about a release.
 */
export function UpdateBanner() {
  const [update, setUpdate] = useState(null);
  const [error, setError] = useState(null);
  // The version answered "Later": not offered again until the app restarts.
  const later = useRef(null);

  useEffect(() => {
    if (!autoCheckEnabled()) return undefined;
    let stale = false;
    // Off the startup path; a failed check (offline) stays silent here and shows in Settings.
    const look = () => {
      check().then(
        (u) => !stale && shouldOffer(u, later.current) && setUpdate(u),
        () => {},
      );
    };
    const first = setTimeout(look, FIRST_CHECK_MS);
    const again = setInterval(look, RECHECK_MS);
    return () => {
      stale = true;
      clearTimeout(first);
      clearInterval(again);
    };
  }, []);

  if (!update) return null;
  return (
    <div className="no-print border-b border-qb-info/40 bg-[#eaf4fb] px-3 py-1.5 text-sm" role="status">
      <div className="flex flex-wrap items-center gap-2">
        <span>
          <strong>Tillhouse {update.version}</strong> is available (you have {update.currentVersion}).
        </span>
        <div className="ml-auto flex gap-2">
          <InstallButton update={update} onError={setError} />
          <button type="button" className="qb-btn qb-btn-secondary h-row-lg px-3" onClick={() => {
              later.current = update.version;
              setUpdate(null);
            }}
          >
            Later
          </button>
        </div>
      </div>
      <ReleaseNotes update={update} />
      {error && <Notice kind="error" text={`The update could not be installed: ${error}`} onDismiss={() => setError(null)} />}
    </div>
  );
}

/** Settings › Updates: current version, automatic checks, and a manual check. */
export function UpdatesPanel() {
  const [version, setVersion] = useState('');
  const [auto, setAuto] = useState(autoCheckEnabled);
  const [state, setState] = useState({ kind: 'idle' });

  useEffect(() => {
    getVersion().then(setVersion, () => setVersion(''));
  }, []);

  const checkNow = async () => {
    setState({ kind: 'checking' });
    try {
      const update = await check();
      setState(update ? { kind: 'available', update } : { kind: 'current', at: new Date() });
    } catch (err) {
      setState({ kind: 'error', text: errorText(err) });
    }
  };

  return (
    <section className="qb-panel max-w-[720px]">
      <h2 className="border-b border-qb-border bg-qb-row-header px-2 py-0.5 text-xs font-semibold uppercase tracking-wide text-qb-ink-muted">Updates</h2>
      <div className="flex flex-col gap-2 p-3 text-sm">
        <div>
          You are using <strong>Tillhouse {version || '…'}</strong>.{' '}
          <span className="text-qb-ink-muted">
            Release notes and installers: <span className="select-all font-mono text-xs">{RELEASES_URL}</span>
          </span>
        </div>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            className="accent-qb-green"
            checked={auto}
            onChange={(e) => {
              setAuto(e.target.checked);
              setAutoCheck(e.target.checked);
            }}
          />
          Check for updates when Tillhouse starts
        </label>
        <div className="flex items-center gap-2">
          <button type="button" className="qb-btn qb-btn-secondary h-row-lg px-3" onClick={checkNow} disabled={state.kind === 'checking'}>
            {state.kind === 'checking' ? 'Checking…' : 'Check for updates'}
          </button>
          {state.kind === 'current' && <span className="text-qb-ink-muted">Tillhouse is up to date.</span>}
        </div>
        {state.kind === 'available' && (
          <div className="rounded-xs border border-qb-info/40 bg-[#eaf4fb] p-2">
            <div className="flex flex-wrap items-center gap-2">
              <span>
                <strong>Tillhouse {state.update.version}</strong> is available.
              </span>
              <span className="ml-auto">
                <InstallButton update={state.update} onError={(text) => setState({ kind: 'error', text })} />
              </span>
            </div>
            <ReleaseNotes update={state.update} />
          </div>
        )}
        {state.kind === 'error' && <Notice kind="error" text={`Could not check for updates: ${state.text}`} onDismiss={() => setState({ kind: 'idle' })} />}
        <PreviousVersion />
        <p className="text-xs text-qb-ink-muted">
          Updates come from Tillhouse’ GitHub releases and are installed only if their signature matches the key built into
          Tillhouse. Before a new version changes your company file, it saves a copy under Settings › File &amp; Data Controls
          (“Before upgrade”). Nothing about your books is sent when checking.
        </p>
      </div>
    </section>
  );
}

/**
 * Go back to the release before this one (Help › Reinstall Previous Version…). The books are backed
 * up first, and Tillhouse refuses when the older version couldn't open them.
 */
function PreviousVersion() {
  const [state, setState] = useState({ kind: 'idle' });
  const look = async () => {
    setState({ kind: 'looking' });
    try {
      setState({ kind: 'plan', plan: await api.getPreviousRelease() });
    } catch (err) {
      setState({ kind: 'error', text: errorText(err) });
    }
  };
  const reinstall = async (previous) => {
    const ok = await askConfirm(
      `Reinstall Tillhouse ${previous.version}? Your company file is backed up first. Tillhouse ${previous.version} is downloaded from its GitHub release, checked against Tillhouse’s signing key, and installed; restart to use it. To come back to this version later, check for updates.`,
      { confirmLabel: 'Back up and reinstall' },
    );
    if (!ok) return;
    setState({ kind: 'installing', previous });
    try {
      setState({ kind: 'done', text: await api.reinstallPreviousRelease() });
    } catch (err) {
      setState({ kind: 'error', text: errorText(err) });
    }
  };
  const plan = state.kind === 'plan' ? state.plan : null;
  return (
    <div className="rounded-xs border border-qb-border p-2">
      <div className="flex flex-wrap items-center gap-2">
        <strong>Go back to the previous version</strong>
        <span className="text-qb-ink-muted">If this version has a problem, reinstall the one before it.</span>
        <button type="button" className="qb-btn qb-btn-secondary ml-auto h-row" onClick={look} disabled={state.kind === 'looking' || state.kind === 'installing'}>
          {state.kind === 'looking' ? 'Looking…' : 'Find the previous version'}
        </button>
      </div>
      {plan && !plan.previous && <p className="mt-1 text-qb-ink-muted">There is no earlier release than {plan.currentVersion}.</p>}
      {plan?.previous && plan.blocked && <Notice kind="error" text={errorText(plan.blocked)} />}
      {plan?.previous && !plan.blocked && (
        <div className="mt-1 flex items-center gap-2">
          <span>
            The previous version is <strong>Tillhouse {plan.previous.version}</strong>
            {plan.previous.publishedAt ? `, released ${plan.previous.publishedAt.slice(0, 10)}` : ''}. It can open this company file.
          </span>
          <button type="button" className="qb-btn qb-btn-primary ml-auto h-row" onClick={() => reinstall(plan.previous)}>
            Back up and reinstall…
          </button>
        </div>
      )}
      {state.kind === 'installing' && <p className="mt-1 text-qb-ink-muted">Backing up and installing Tillhouse {state.previous.version}…</p>}
      {state.kind === 'done' && (
        <div className="mt-1 flex items-center gap-2">
          <Notice kind="success" text={state.text} />
          <button type="button" className="qb-btn qb-btn-primary h-row" onClick={() => relaunch()}>
            Restart now
          </button>
        </div>
      )}
      {state.kind === 'error' && <Notice kind="error" text={state.text} onDismiss={() => setState({ kind: 'idle' })} />}
    </div>
  );
}
