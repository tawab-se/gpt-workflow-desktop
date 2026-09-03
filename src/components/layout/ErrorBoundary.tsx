import { Component, type ErrorInfo, type ReactNode } from "react";

import { Button } from "@/components/ui/button";

/**
 * The last thing between a render exception and a white window.
 *
 * A desktop app has no address bar and no reload button: when a component
 * throws, React unmounts the whole tree and the user is left with a blank
 * window and no way back other than quitting. This catches that, says what
 * happened, and offers the two ways out — try rendering again, or reload the
 * webview.
 *
 * Nothing in the backend is affected by a render failure: runs, proposals and
 * the database are all on the other side of the IPC boundary, so recovering is
 * genuinely just a re-render.
 */
interface Props {
  children: ReactNode;
}

interface State {
  error: Error | null;
}

export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    // The console is where a developer looks and where a support log picks it
    // up; the component stack is the half that says *which* component threw.
    console.error("Interface error:", error, info.componentStack);
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;

    return (
      <div className="bg-background grid h-full place-items-center px-6">
        <div className="max-w-md space-y-3 text-center">
          <p className="text-foreground font-medium">
            Something in the interface stopped working
          </p>
          <p className="text-muted-foreground text-ui">
            Your projects, proposals and history are safe — this is the window,
            not your work.
          </p>
          <pre className="text-muted-foreground bg-muted/50 max-h-32 overflow-auto rounded-md p-2 text-left font-mono text-[11px] whitespace-pre-wrap">
            {error.message}
          </pre>
          <div className="flex justify-center gap-2">
            <Button size="sm" onClick={() => this.setState({ error: null })}>
              Try again
            </Button>
            <Button
              size="sm"
              variant="outline"
              onClick={() => window.location.reload()}
            >
              Reload
            </Button>
          </div>
        </div>
      </div>
    );
  }
}
