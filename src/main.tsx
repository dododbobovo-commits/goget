import { tr } from "./i18n";
import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ToastProvider } from "./components/ui";
import "./styles.css";
import { applyTheme } from "./theme";

applyTheme();

/** Shows the error instead of a blank window if rendering ever fails. */
class ErrorBoundary extends React.Component<{ children: React.ReactNode }, { error: Error | null }> {
  state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-10 text-center">
        <div className="text-base font-semibold text-bad">{tr("Ошибка интерфейса")}</div>
        <div className="selectable max-w-xl font-mono text-xs text-dim">{String(this.state.error)}</div>
        <button className="mt-2 cursor-pointer rounded-md bg-accent px-4 py-2 text-sm text-white" onClick={() => this.setState({ error: null })}>
          {tr("Продолжить")}
        </button>
      </div>
    );
  }
}

if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
  const { installDevMock } = await import("./devmock");
  installDevMock();
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary>
      <ToastProvider>
        <App />
      </ToastProvider>
    </ErrorBoundary>
  </React.StrictMode>,
);
