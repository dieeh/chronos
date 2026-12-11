import { Component, type ErrorInfo, type ReactNode } from "react";
import { AlertTriangle, Check, Copy, RotateCcw } from "lucide-react";

interface ErrorBoundaryProps {
  children: ReactNode;
}

interface ErrorBoundaryState {
  hasError: boolean;
  error: Error | null;
  componentStack: string | null;
  copied: boolean;
}

export class ErrorBoundary extends Component<
  ErrorBoundaryProps,
  ErrorBoundaryState
> {
  constructor(props: ErrorBoundaryProps) {
    super(props);
    this.state = {
      hasError: false,
      error: null,
      componentStack: null,
      copied: false,
    };
  }

  static getDerivedStateFromError(error: Error): Partial<ErrorBoundaryState> {
    return {
      hasError: true,
      error,
    };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    this.setState({
      error,
      componentStack: info.componentStack ?? null,
    });
  }

  private handleReload = () => {
    window.location.reload();
  };

  private handleCopyDetail = async () => {
    const { error, componentStack } = this.state;
    const lines = [
      `Chronos UI Error: ${error?.name ?? "Error"}: ${error?.message ?? "Error desconocido"}`,
      error?.stack ? `\nStack:\n${error.stack}` : "",
      componentStack ? `\nComponent Stack:${componentStack}` : "",
    ];
    const detail = lines.filter(Boolean).join("\n");
    try {
      await navigator.clipboard.writeText(detail);
      this.setState({ copied: true });
      window.setTimeout(() => {
        this.setState({ copied: false });
      }, 2200);
    } catch {
      // Clipboard API unavailable
    }
  };

  render(): ReactNode {
    if (!this.state.hasError) {
      return this.props.children;
    }

    const errorMessage =
      this.state.error?.message?.trim() ||
      "Se produjo un error inesperado en la interfaz.";

    return (
      <div
        data-tauri-drag-region
        className="flex h-screen w-screen items-center justify-center rounded-xl border border-black/[0.10] bg-neutral-100/95 p-6 text-neutral-900 dark:border-white/[0.10] dark:bg-neutral-950/95 dark:text-neutral-100"
      >
        <div className="w-full max-w-md rounded-2xl border border-black/[0.08] bg-white/95 p-6 shadow-2xl backdrop-blur-2xl dark:border-white/[0.12] dark:bg-neutral-900/95">
          <div className="flex items-start gap-3">
            <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-red-500/12 text-red-500 dark:bg-red-500/20">
              <AlertTriangle className="h-5 w-5" />
            </div>
            <div className="min-w-0 flex-1">
              <h1 className="text-sm font-semibold tracking-tight text-neutral-900 dark:text-neutral-100">
                Chronos encontró un problema
              </h1>
              <p className="mt-1 text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
                La vista actual no se pudo renderizar correctamente. Puedes
                recargar la aplicación o copiar el detalle técnico.
              </p>
            </div>
          </div>

          <div className="mt-4 max-h-32 overflow-y-auto rounded-xl border border-black/[0.06] bg-neutral-50/90 p-3 font-mono text-[11px] leading-relaxed text-red-600 select-text dark:border-white/[0.08] dark:bg-neutral-950/70 dark:text-red-400">
            {errorMessage}
          </div>

          <div className="mt-5 flex items-center justify-end gap-2">
            <button
              type="button"
              onClick={() => void this.handleCopyDetail()}
              className="inline-flex items-center gap-1.5 rounded-lg border border-black/[0.08] bg-white px-3 py-1.5 text-xs font-medium text-neutral-700 shadow-sm transition-colors hover:bg-neutral-50 dark:border-white/[0.10] dark:bg-neutral-800 dark:text-neutral-200 dark:hover:bg-neutral-700"
            >
              {this.state.copied ? (
                <>
                  <Check className="h-3.5 w-3.5 text-emerald-500" />
                  <span>Copiado</span>
                </>
              ) : (
                <>
                  <Copy className="h-3.5 w-3.5" />
                  <span>Copiar detalle</span>
                </>
              )}
            </button>

            <button
              type="button"
              onClick={this.handleReload}
              className="inline-flex items-center gap-1.5 rounded-lg bg-blue-500 px-3.5 py-1.5 text-xs font-semibold text-white shadow-sm transition-colors hover:bg-blue-600 active:scale-[0.99]"
            >
              <RotateCcw className="h-3.5 w-3.5" />
              <span>Recargar aplicación</span>
            </button>
          </div>
        </div>
      </div>
    );
  }
}
