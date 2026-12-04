import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import PopoutWindow from "./chrome/PopoutWindow";
import { parsePopoutWindowKind } from "./chrome/popoutModel";
import MobileApp from "./mobile/MobileApp";
import { readRemoteViewMode, shouldUseMobileApp } from "./mobile/mobileRouting";
import { isTauriRuntime } from "./transport";
import "./index.css";

let storedPreference: ReturnType<typeof readRemoteViewMode> = "auto";
try {
  storedPreference = readRemoteViewMode(window.localStorage);
} catch {
  storedPreference = "auto";
}

const popoutKind = parsePopoutWindowKind(window.location.search);
const useMobile =
  !popoutKind &&
  shouldUseMobileApp({
    isTauri: isTauriRuntime(),
    search: window.location.search,
    coarsePointer: window.matchMedia("(pointer: coarse)").matches,
    userAgent: navigator.userAgent,
    width: window.innerWidth,
    preference: storedPreference,
  });

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {popoutKind ? <PopoutWindow kind={popoutKind} /> : useMobile ? <MobileApp /> : <App />}
  </React.StrictMode>,
);
