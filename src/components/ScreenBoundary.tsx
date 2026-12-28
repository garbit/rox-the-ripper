// A screen that breaks shows what went wrong in its own place, and the rest
// of the window (the sidebar, the other screens) carries on working.

import { Component, type ErrorInfo, type ReactNode } from "react";
import { reportWindowError } from "../lib/backend";
import { Icon } from "./Icon";

interface Props {
  /** The screen's name, for its heading. */
  title: string;
  /** This is the Rip screen, so going back to it is no way out. */
  isRip: boolean;
  onGoToRip: () => void;
  children: ReactNode;
}

interface State {
  error: Error | null;
}

export class ScreenBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: unknown): State {
    return { error: error instanceof Error ? error : new Error(String(error)) };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    reportWindowError(`${this.props.title} screen: ${error.message}${info.componentStack ?? ""}`);
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    const { title, isRip, onGoToRip } = this.props;
    return (
      <main className="page">
        <header className="page__header" data-tauri-drag-region>
          <h1 data-tauri-drag-region>{title}</h1>
        </header>
        <div className="page__body page__body--form">
          <div className="crashed" role="alert">
            <Icon name="alert" size={22} />
            <h2>This screen ran into a problem</h2>
            <p>
              Nothing you were working on has been lost: ripping and filing carry on without this screen.
              {isRip ? " Try showing it again." : " Go back to Rip, then try this screen again."}
            </p>
            <p className="crashed__detail">{error.message}</p>
            <div className="crashed__actions">
              {isRip ? (
                <button type="button" className="btn btn--primary" onClick={() => this.setState({ error: null })}>
                  Show Rip again
                </button>
              ) : (
                <button type="button" className="btn btn--primary" onClick={onGoToRip}>
                  Go back to Rip
                </button>
              )}
            </div>
          </div>
        </div>
      </main>
    );
  }
}
