import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { MenuBarPanel } from "./components/MenuBarPanel";
import "./styles.css";

// The same page serves the window and the small panel under the menu bar icon.
const label = (window as { __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } } })
  .__TAURI_INTERNALS__?.metadata?.currentWindow?.label;
const panel = label === "panel";
if (panel) document.documentElement.classList.add("panel");

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>{panel ? <MenuBarPanel /> : <App />}</React.StrictMode>,
);
