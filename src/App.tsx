import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { getAppInfo, setApiKey, hasApiKey, clearApiKey, type AppInfo } from "@/lib/ipc";
import { getSetting, setSetting } from "@/lib/settings";

const LAUNCH_COUNT_KEY = "launch_count";

function App() {
  const [appInfo, setAppInfo] = useState<AppInfo | null>(null);
  const [launchCount, setLaunchCount] = useState<number | null>(null);
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [keyStored, setKeyStored] = useState<boolean | null>(null);
  const [status, setStatus] = useState("");

  useEffect(() => {
    getAppInfo().then(setAppInfo);
    hasApiKey().then(setKeyStored);

    (async () => {
      const current = await getSetting(LAUNCH_COUNT_KEY);
      const next = (current ? parseInt(current, 10) : 0) + 1;
      await setSetting(LAUNCH_COUNT_KEY, String(next));
      setLaunchCount(next);
    })();
  }, []);

  async function handleSaveKey() {
    if (!apiKeyInput.trim()) return;
    await setApiKey(apiKeyInput.trim());
    setApiKeyInput("");
    setKeyStored(true);
    setStatus("API key stored in the OS credential manager.");
  }

  async function handleClearKey() {
    await clearApiKey();
    setKeyStored(false);
    setStatus("API key cleared.");
  }

  return (
    <main className="min-h-screen bg-background text-foreground p-8 flex flex-col items-center gap-6">
      <h1 className="text-2xl font-semibold">gpt-workflow-desktop</h1>

      <Card className="w-full max-w-md">
        <CardHeader>
          <CardTitle>App Info (typed IPC round-trip)</CardTitle>
          <CardDescription>
            Fetched from Rust via <code>get_app_info</code>
          </CardDescription>
        </CardHeader>
        <CardContent className="text-sm space-y-1">
          {appInfo ? (
            <>
              <p>Name: {appInfo.name}</p>
              <p>Version: {appInfo.version}</p>
              <p>Tauri: {appInfo.tauriVersion}</p>
            </>
          ) : (
            <p>Loading…</p>
          )}
        </CardContent>
      </Card>

      <Card className="w-full max-w-md">
        <CardHeader>
          <CardTitle>Persisted setting</CardTitle>
          <CardDescription>Stored in SQLite, survives restart</CardDescription>
        </CardHeader>
        <CardContent className="text-sm">
          {launchCount !== null ? (
            <p>This app has been launched {launchCount} time(s).</p>
          ) : (
            <p>Loading…</p>
          )}
        </CardContent>
      </Card>

      <Card className="w-full max-w-md">
        <CardHeader>
          <CardTitle>API key</CardTitle>
          <CardDescription>
            Stored via the OS credential manager (Windows Credential Manager on
            Windows). The value never returns to this window.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <p className="text-sm">
            Status:{" "}
            {keyStored === null ? "checking…" : keyStored ? "key stored" : "no key stored"}
          </p>
          <div className="space-y-1">
            <Label htmlFor="api-key">API key</Label>
            <Input
              id="api-key"
              type="password"
              value={apiKeyInput}
              onChange={(e) => setApiKeyInput(e.target.value)}
              placeholder="sk-..."
            />
          </div>
          <div className="flex gap-2">
            <Button onClick={handleSaveKey}>Save key</Button>
            <Button variant="outline" onClick={handleClearKey}>
              Clear key
            </Button>
          </div>
          {status && <p className="text-sm text-muted-foreground">{status}</p>}
        </CardContent>
      </Card>
    </main>
  );
}

export default App;
