import { usesMobileShell } from "../ios/posture.ts";

export const REMOTE_VIEW_MODE_KEY = "sparkmux.remoteViewMode";

export type RemoteViewMode = "auto" | "mobile" | "desktop";

export interface ViewModeStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export function readRemoteViewMode(storage: ViewModeStorage | null | undefined): RemoteViewMode {
  if (!storage) return "auto";
  try {
    const raw = storage.getItem(REMOTE_VIEW_MODE_KEY);
    if (raw === "mobile" || raw === "desktop" || raw === "auto") return raw;
  } catch {
    /* private mode */
  }
  return "auto";
}

export function writeRemoteViewMode(
  storage: ViewModeStorage | null | undefined,
  mode: RemoteViewMode,
): void {
  if (!storage) return;
  try {
    if (mode === "auto") storage.removeItem(REMOTE_VIEW_MODE_KEY);
    else storage.setItem(REMOTE_VIEW_MODE_KEY, mode);
  } catch {
    /* private mode */
  }
}

export function parseViewQueryParam(search: string): RemoteViewMode | null {
  try {
    const params = new URLSearchParams(search);
    const val = params.get("view")?.trim().toLowerCase();
    if (val === "mobile" || val === "desktop" || val === "auto") return val;
  } catch {
    /* malformed search string */
  }
  return null;
}

export interface MobileAppRoutingInput {
  isTauri: boolean;
  search: string;
  coarsePointer: boolean;
  userAgent: string;
  width: number;
  preference?: RemoteViewMode | null;
}

/**
 * Dedicated mobile view routing.
 * Never activates inside the Tauri desktop app.
 * Query param `?view=mobile|desktop` overrides stored preference; stored preference overrides auto detection.
 */
export function shouldUseMobileApp(input: MobileAppRoutingInput): boolean {
  if (input.isTauri) return false;
  const query = parseViewQueryParam(input.search);
  if (query === "mobile") return true;
  if (query === "desktop") return false;
  if (input.preference === "mobile") return true;
  if (input.preference === "desktop") return false;
  if (usesMobileShell({ coarsePointer: input.coarsePointer, userAgent: input.userAgent })) {
    return true;
  }
  return input.width > 0 && input.width < 680;
}
