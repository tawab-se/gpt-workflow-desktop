import React from "react";
import ReactDOM from "react-dom/client";

// Bundled with the app, never fetched from a CDN (AGENTS.md section 23).
import "@fontsource-variable/geist";
import "@fontsource-variable/geist-mono";

import App from "./App";
import { ErrorBoundary } from "@/components/layout/ErrorBoundary";
import "./index.css";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {/* Outside App, so a throw in the shell still has somewhere to land. */}
    <ErrorBoundary>
      <App />
    </ErrorBoundary>
  </React.StrictMode>,
);
