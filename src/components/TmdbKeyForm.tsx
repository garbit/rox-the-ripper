import { useState, type FormEvent } from "react";
import { TMDB_KEY_PAGE } from "../lib/copy";
import { useApp } from "../lib/store";
import { Icon } from "./Icon";
import { useAction } from "./ui";

/**
 * Enter or replace the TMDB key. The key is tried against TMDB before it is
 * saved, so a typo is caught here and not on the next disc.
 */
export function TmdbKeyForm({ onDone }: { onDone?: () => void }) {
  const { backend, state, saveSettings } = useApp();
  const action = useAction();
  const saved = state.settings.tmdb_credential;
  const [value, setValue] = useState("");
  const [untested, setUntested] = useState(false);

  const key = value.trim();
  const save = async (test: boolean) => {
    const ok = await action.run(async () => {
      if (test) await backend.testTmdb(key);
      await saveSettings({ tmdb_credential: key });
    });
    setUntested(!ok && test);
    if (ok) {
      setValue("");
      onDone?.();
    }
  };
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (key) void save(true);
  };

  return (
    <form className="keyform" onSubmit={submit}>
      <div className="keyform__row">
        <input
          type="password"
          className="input"
          value={value}
          onChange={(e) => {
            setValue(e.target.value);
            setUntested(false);
            action.clear();
          }}
          placeholder={saved ? "Paste a new key to replace the saved one" : "Paste your API key or read access token"}
          aria-label="TMDB API key"
          autoComplete="off"
          spellCheck={false}
        />
        <button type="submit" className="btn btn--primary" disabled={!key || action.busy}>
          {action.busy ? "Checking…" : "Check and save"}
        </button>
      </div>
      {action.error && (
        <p className="keyform__error">
          {action.error}.{" "}
          {untested && (
            <button type="button" className="link" onClick={() => void save(false)}>
              Save it without checking
            </button>
          )}
        </p>
      )}
      <p className="keyform__help">
        Keys are free: on themoviedb.org, go to Settings, then API. Either the API key or the read access
        token works.{" "}
        <button type="button" className="link" onClick={() => void backend.openUrl(TMDB_KEY_PAGE)}>
          Open TMDB's key page
          <Icon name="external" size={12} />
        </button>
      </p>
    </form>
  );
}
