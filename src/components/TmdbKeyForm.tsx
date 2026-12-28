import { useState, type ClipboardEvent, type FormEvent } from "react";
import { TMDB_KEY_PAGE, TMDB_LOGIN, TMDB_SIGNUP } from "../lib/copy";
import { useApp } from "../lib/store";
import { Icon } from "./Icon";
import { useAction } from "./ui";

/**
 * Tidy a key as pasted: copies from web pages often bring spaces, line
 * breaks, quotes or the "Bearer " prefix from TMDB's examples with them.
 * Mirrors `clean_credential` on the Rust side.
 */
export function cleanKey(raw: string): string {
  let text = raw.replace(/\s+/g, "");
  if (/^bearer/i.test(text) && text.length > 6) text = text.slice(6);
  text = text.replace(/^api_key=/, "").replace(/^Authorization:/, "");
  return text.replace(/^["'`<>]+|["'`<>]+$/g, "");
}

/** What is wrong with a key, judged from its shape alone, if anything. */
function shapeProblem(key: string): string | null {
  if (key.startsWith("eyJ")) {
    return key.split(".").length === 3 && key.length > 100
      ? null
      : "That looks like part of the read access token. It's long: copy all of it, from eyJ to the end.";
  }
  if (/^[0-9a-f]{32}$/i.test(key)) return null;
  if (/^[0-9a-f]+$/i.test(key)) return "That looks like part of the API key, which is 32 letters and numbers. Copy all of it.";
  return null;
}

/** A refusal from TMDB, in words that say what to do. */
function explain(error: string): string {
  if (/rejected|401|403|unauthori/i.test(error)) {
    return "TMDB didn't accept that key. Check you copied all of it, from the API Read Access Token box (or the API Key box) on TMDB's API page";
  }
  if (/reach|network|timed out|dns|connect/i.test(error)) {
    return "Couldn't reach TMDB to check the key. Is this computer online?";
  }
  return error;
}

/**
 * Enter or replace the TMDB key. The key is tried against TMDB before it is
 * saved, so a mistake is caught here and not on the next disc. Pasting checks
 * it straight away.
 */
export function TmdbKeyForm({ onDone }: { onDone?: () => void }) {
  const { backend, state, saveSettings } = useApp();
  const action = useAction();
  const saved = state.settings.tmdb_credential;
  const [value, setValue] = useState("");
  const [untested, setUntested] = useState(false);
  const [accepted, setAccepted] = useState(false);
  const [message, setMessage] = useState<string | null>(null);

  const save = async (raw: string, test: boolean) => {
    const key = cleanKey(raw);
    if (!key) return;
    const problem = test ? shapeProblem(key) : null;
    if (problem) {
      setMessage(problem);
      return;
    }
    setMessage(null);
    const ok = await action.run(async () => {
      if (test) {
        try {
          await backend.testTmdb(key);
        } catch (error) {
          throw new Error(explain(String(error instanceof Error ? error.message : error)));
        }
      }
      await saveSettings({ tmdb_credential: key });
    });
    setUntested(!ok && test);
    setAccepted(ok);
    if (ok) {
      setValue("");
      onDone?.();
    }
  };
  const submit = (event: FormEvent) => {
    event.preventDefault();
    void save(value, true);
  };
  const paste = (event: ClipboardEvent<HTMLInputElement>) => {
    const pasted = event.clipboardData.getData("text");
    if (!pasted) return;
    event.preventDefault();
    setValue(cleanKey(pasted));
    action.clear();
    void save(pasted, true);
  };

  const error = message ?? action.error;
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
            setAccepted(false);
            setMessage(null);
            action.clear();
          }}
          onPaste={paste}
          placeholder={saved ? "Paste a new key to replace the saved one" : "Paste the key here"}
          aria-label="TMDB key"
          autoComplete="off"
          spellCheck={false}
        />
        <button type="submit" className="btn btn--primary" disabled={!value.trim() || action.busy}>
          {action.busy ? "Checking…" : "Check and save"}
        </button>
      </div>
      {error && (
        <p className="keyform__error">
          {error.replace(/\.$/, "")}.{" "}
          {untested && /reach/i.test(error) && (
            <button type="button" className="link" onClick={() => void save(value, false)}>
              Save it anyway and check later
            </button>
          )}
        </p>
      )}
      {accepted && !error && <p className="keyform__ok">TMDB accepted the key. It's saved.</p>}
    </form>
  );
}

/**
 * Check the key saved already, as it is: for one saved without TMDB checking it. Once TMDB takes it,
 * every rip the old key was refused for is looked up again by itself.
 */
export function CheckSavedKey() {
  const { backend, state } = useApp();
  const action = useAction();
  const saved = state.settings.tmdb_credential;
  const [accepted, setAccepted] = useState(false);
  if (!saved) return null;
  const check = () =>
    void action
      .run(async () => {
        try {
          await backend.testTmdb(saved);
        } catch (error) {
          throw new Error(explain(String(error instanceof Error ? error.message : error)));
        }
      })
      .then(setAccepted);
  return (
    <div className="keyform">
      <button type="button" className="btn btn--sm" disabled={action.busy} onClick={check}>
        {action.busy ? "Checking…" : "Check it now"}
      </button>
      {action.error && <p className="keyform__error">{action.error.replace(/\.$/, "")}.</p>}
      {accepted && !action.error && <p className="keyform__ok">TMDB accepted the key.</p>}
    </div>
  );
}

/** Copy `text`, falling back to the old way where the clipboard API is closed. */
async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const area = document.createElement("textarea");
    area.value = text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.append(area);
    area.select();
    document.execCommand("copy");
    area.remove();
  }
}

function CopyField({ label, value }: { label: string; value: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="copyfield">
      <span className="copyfield__label">{label}</span>
      <code className="copyfield__value">{value}</code>
      <button
        type="button"
        className="btn btn--sm"
        onClick={() =>
          void copyText(value).then(() => {
            setCopied(true);
            setTimeout(() => setCopied(false), 1500);
          })
        }
      >
        <Icon name={copied ? "check" : "copy"} size={12} />
        {copied ? "Copied" : "Copy"}
      </button>
    </div>
  );
}

/** The whole way to a TMDB key, one step at a time, for someone who has never seen TMDB. */
export function TmdbGuide() {
  const { backend } = useApp();
  const open = (url: string) => () => void backend.openUrl(url);
  const [shown, setShown] = useState<0 | 1 | 2>(0);

  return (
    <ol className="guide">
      <li className={`guide__step${shown === 0 ? " guide__step--open" : ""}`}>
        <button type="button" className="guide__title" onClick={() => setShown(0)}>
          <span className="guide__n">1</span>
          Make a free TMDB account
        </button>
        {shown === 0 && (
          <div className="guide__body">
            <p>Sign up, then confirm the email TMDB sends you.</p>
            <div className="guide__actions">
              <button type="button" className="btn btn--primary btn--sm" onClick={open(TMDB_SIGNUP)}>
                Open the sign-up page
                <Icon name="external" size={12} />
              </button>
              <button type="button" className="btn btn--sm" onClick={() => setShown(1)}>
                Done, or I already have one
              </button>
            </div>
          </div>
        )}
      </li>

      <li className={`guide__step${shown === 1 ? " guide__step--open" : ""}`}>
        <button type="button" className="guide__title" onClick={() => setShown(1)}>
          <span className="guide__n">2</span>
          Ask TMDB for a key
        </button>
        {shown === 1 && (
          <div className="guide__body">
            <p>
              On TMDB's API page, request a key as a <strong>Developer</strong> and fill in the form with these:
            </p>
            <div className="copyfields">
              <CopyField label="Type of use" value="Personal" />
              <CopyField label="Application name" value="RoxTheRipper" />
              <CopyField label="Application URL" value="http://localhost" />
              <CopyField
                label="Application summary"
                value="Names my own DVD rips so they show up properly in my home media library. Personal, non-commercial use."
              />
            </div>
            <div className="guide__actions">
              <button type="button" className="btn btn--primary btn--sm" onClick={open(TMDB_KEY_PAGE)}>
                Open TMDB's API page
                <Icon name="external" size={12} />
              </button>
              <button type="button" className="btn btn--sm" onClick={open(TMDB_LOGIN)}>
                Log in to TMDB
                <Icon name="external" size={12} />
              </button>
              <button type="button" className="btn btn--sm" onClick={() => setShown(2)}>
                I have a key
              </button>
            </div>
          </div>
        )}
      </li>

      <li className={`guide__step${shown === 2 ? " guide__step--open" : ""}`}>
        <button type="button" className="guide__title" onClick={() => setShown(2)}>
          <span className="guide__n">3</span>
          Paste the key
        </button>
        {shown === 2 && (
          <div className="guide__body">
            <p>
              Copy the <strong>API Read Access Token</strong> from TMDB's API page and paste it here.
            </p>
            <TmdbKeyForm />
            <button type="button" className="link" onClick={open(TMDB_KEY_PAGE)}>
              Open TMDB's API page again
              <Icon name="external" size={12} />
            </button>
          </div>
        )}
      </li>
    </ol>
  );
}
