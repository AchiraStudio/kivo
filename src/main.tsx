import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ThemeProvider } from "./components/ThemeProvider";
import { ToastProvider } from "./components/ui/Toast";
import WhatsAppChooserHost from "./components/whatsapp/WhatsAppChooser";
import CrashReportBanner from "./components/common/CrashReportBanner";
import PairingGate from "./components/common/PairingGate";
import "@fontsource-variable/manrope";
import "./index.css";
import { isMobilePlatform } from "./lib/runtime";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ThemeProvider defaultTheme={isMobilePlatform() ? "system" : "dark"} storageKey="kivo-theme">
      <ToastProvider>
        <App />
        <WhatsAppChooserHost />
        <CrashReportBanner />
        <PairingGate />
      </ToastProvider>
    </ThemeProvider>
  </React.StrictMode>
);