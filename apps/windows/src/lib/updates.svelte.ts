// Update state (UPDATES_SPEC section 7). The backend owns the state machine; this mirrors it for the UI.
import { api, type UpdateState } from "../api";

export const upd = $state({ s: { state: "idle" } as UpdateState, dismissed: "" });

let started = false;
/** Called once at app start; subscribes to `update-state` and reads the current state. No network. */
export async function initUpdates(): Promise<() => void> {
  if (started) return () => {};
  started = true;
  const un = await api.onUpdate((s) => (upd.s = s));
  try { upd.s = await api.updateState(); } catch { /* backend not ready: stay idle */ }
  return () => { un(); started = false; };
}

/** Version string the banner/dismissal refers to, or "" when no banner applies. */
export function bannerKey(s: UpdateState): string {
  if (s.state === "available") return `a:${s.version}`;
  if (s.state === "ready") return `r:${s.path}`;
  return "";
}

export function mb(n: number): string { return (n / 1_000_000).toFixed(1) + " MB"; }

export function describe(s: UpdateState): string {
  switch (s.state) {
    case "idle": return "No check yet.";
    case "checking": return "Checking for updates…";
    case "up_to_date": return "You're up to date.";
    case "available": return `Version ${s.version} is available (${mb(s.size)}).`;
    case "downloading": return `Downloading… ${mb(s.received)} of ${mb(s.total)}`;
    case "verifying": return "Verifying download…";
    case "ready": return "Update downloaded and verified. Ready to install.";
    case "failed": return failText(s.stage, s.class);
  }
}

function failText(stage: string, cls: string): string {
  switch (cls) {
    case "network": return "Couldn't reach GitHub. Check your connection and retry.";
    case "auth": return "GitHub rejected the token, or it has no access to this repository.";
    case "rate_limited": return "GitHub rate limit reached. Try again later.";
    case "no_release": return "No release has been published yet.";
    case "no_usable_update": return "No usable update in the latest release.";
    case "size": return "The update was larger than allowed and was discarded.";
    case "host": return "The update pointed at an address that is not allowed and was refused.";
    case "hash": return "The download failed its integrity check and was deleted. It was not installed.";
    case "disk": return "Couldn't write the update to disk.";
    case "install": return "Couldn't start the installer. The app is still running; restart it before trying again.";
  }
  return `Update ${stage} failed.`;
}
