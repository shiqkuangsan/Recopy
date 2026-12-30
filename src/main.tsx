import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./i18n";
import "./index.css";
import { hasLiquidGlass } from "./lib/glass";
import { getDocumentBackgroundColor } from "./lib/panel-style";

const isMacOS = /Mac/.test(navigator.userAgent);
const pageParam = new URLSearchParams(window.location.search).get("page");
const documentBackgroundColor = getDocumentBackgroundColor({ isMac: isMacOS, page: pageParam });
document.documentElement.style.backgroundColor = documentBackgroundColor;
// CSS hook: solid-surface fallback applies to macOS's transparent windows only.
document.documentElement.setAttribute("data-platform", isMacOS ? "macos" : "other");
// Enables the macOS 26+ design tokens and the `glass:` variant in index.css.
document.documentElement.setAttribute("data-glass", hasLiquidGlass(isMacOS) ? "on" : "off");
document.documentElement.setAttribute("data-page", pageParam ?? "main");
document.body.style.backgroundColor = documentBackgroundColor;

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
