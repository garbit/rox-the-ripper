import { useState, type FormEvent } from "react";
import { onMac } from "../lib/backend";
import { MAKEMKV_BETA_KEY, MAKEMKV_BUY, MAKEMKV_DOWNLOAD } from "../lib/copy";
import { size } from "../lib/format";
import { useApp } from "../lib/store";
import type { InstallStep } from "../lib/types";
import { Icon } from "./Icon";
import { Banner, ProgressBar, useAction } from "./ui";

function stepText(step: InstallStep): string {
  switch (step.step) {
    case "finding_release":
      return "Finding the latest version on makemkv.com…";
    case "downloading":
      return step.total
        ? `Downloading: ${size(step.done)} of ${size(step.total)}`
        : `Downloading: ${size(step.done)}`;
    case "checking":
      return "Checking it is the genuine file from makemkv.com…";
    case "installing":
      return "Copying MakeMKV into your Applications folder…";
    case "done":
      return `MakeMKV ${step.version} is installed.`;
  }
}

/** What a screen reader is told of `step`: its stage alone, as the figures change at every step of the download. */
function stepSays(step: InstallStep): string {
  return step.step === "downloading" ? "Downloading MakeMKV…" : stepText(step);
}

function stepFraction(step: InstallStep): number | null {
  if (step.step === "downloading" && step.total) return step.done / step.total;
  if (step.step === "checking" || step.step === "installing") return 1;
  return null;
}

/**
 * Get MakeMKV onto this computer. On a Mac, one button downloads, checks and
 * installs it; elsewhere, and for anyone who prefers it, the steps by hand.
 */
export function MakemkvInstall({ update = false }: { update?: boolean }) {
  const { backend, refreshPreflight, useMakemkv } = useApp();
  const action = useAction();
  const [step, setStep] = useState<InstallStep | null>(null);
  const [byHand, setByHand] = useState(!onMac);

  const install = () =>
    void action.run(async () => {
      setStep({ step: "finding_release" });
      await backend.installMakemkv(setStep);
      await backend.checkAgain();
      await refreshPreflight();
    });
  const locate = () =>
    void action.run(async () => {
      const picked = await backend.pickFile("Find MakeMKV");
      if (picked) await useMakemkv(picked);
    });

  const done = step?.step === "done" && !action.busy && !action.error;
  const verb = update ? "Update" : "Install";

  return (
    <div className="mkinstall">
      {onMac && !done && (
        <>
          <div className="mkinstall__row">
            <button type="button" className="btn btn--primary" disabled={action.busy} onClick={install}>
              <Icon name="download" size={14} />
              {action.busy ? `${verb === "Update" ? "Updating" : "Installing"}…` : `${verb} MakeMKV for me`}
            </button>
            {!action.busy && (
              <button type="button" className="link" onClick={() => setByHand((v) => !v)}>
                {byHand ? "Hide the steps" : "I'd rather do it myself"}
              </button>
            )}
          </div>
          <p className="sr-only" aria-live="polite">
            {step && action.busy ? stepSays(step) : ""}
          </p>
          {step && action.busy && (
            <div className="mkinstall__progress">
              <span>{stepText(step)}</span>
              <ProgressBar fraction={stepFraction(step)} />
            </div>
          )}
          {!step && (
            <p className="mkinstall__small muted">
              From makemkv.com, checked against MakeMKV's published checksum. Installing accepts MakeMKV's licence.
            </p>
          )}
        </>
      )}
      {done && step?.step === "done" && <Banner tone="ok">{stepText(step)}</Banner>}
      {action.error && <Banner tone="err">{action.error}</Banner>}

      {byHand && !done && (
        <ol className="handsteps">
          <li>
            <button type="button" className="btn btn--sm" onClick={() => void backend.openUrl(MAKEMKV_DOWNLOAD)}>
              Open makemkv.com
              <Icon name="external" size={12} />
            </button>{" "}
            and download MakeMKV for {onMac ? "Mac OS X" : navigator.userAgent.includes("Windows") ? "Windows" : "your system"}.
            {!onMac && !navigator.userAgent.includes("Windows") && " On Linux, follow the forum link on that page to build it."}
          </li>
          <li>
            {onMac
              ? "Open the downloaded .dmg file, click Agree, then drag MakeMKV into the Applications folder."
              : "Run the installer and accept its defaults."}
          </li>
          <li>Come back here and click Check again at the top right.</li>
          <li>
            Installed it somewhere unusual?{" "}
            <button type="button" className="link" onClick={locate}>
              Show RoxTheRipper where it is…
            </button>
          </li>
        </ol>
      )}
    </div>
  );
}

/**
 * Give MakeMKV a key: a purchased one, or the free beta key MakeMKV posts on
 * its forum every month or two.
 */
export function MakemkvKeyForm({ lead = "Or enter a key.", onDone }: { lead?: string; onDone?: () => void }) {
  const { backend, refreshPreflight } = useApp();
  const action = useAction();
  const [key, setKey] = useState("");
  const [saved, setSaved] = useState(false);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    const value = key.trim();
    if (!value) return;
    void action
      .run(async () => {
        await backend.registerMakemkv(value);
        await backend.checkAgain();
        await refreshPreflight();
      })
      .then((ok) => {
        setSaved(ok);
        if (ok) setKey("");
        if (ok) onDone?.();
      });
  };

  return (
    <form className="keyform" onSubmit={submit}>
      <p className="keyform__help">
        {lead}{" "}
        <button type="button" className="link" onClick={() => void backend.openUrl(MAKEMKV_BETA_KEY)}>
          Get the free beta key
          <Icon name="external" size={12} />
        </button>{" "}
        ·{" "}
        <button type="button" className="link" onClick={() => void backend.openUrl(MAKEMKV_BUY)}>
          Buy a permanent key
          <Icon name="external" size={12} />
        </button>
      </p>
      <div className="keyform__row">
        <input
          className="input"
          value={key}
          onChange={(e) => {
            setKey(e.target.value);
            setSaved(false);
            action.clear();
          }}
          placeholder="Paste a MakeMKV key (T-…)"
          aria-label="MakeMKV registration key"
          autoComplete="off"
          spellCheck={false}
        />
        <button type="submit" className="btn" disabled={!key.trim() || action.busy}>
          {action.busy ? "Registering…" : "Register"}
        </button>
      </div>
      {action.error && (
        // MakeMKV's own refusals come as sentences; some of the app's don't.
        <p className="keyform__error">{/[.!?]$/.test(action.error) ? action.error : `${action.error}.`}</p>
      )}
      {saved && <p className="keyform__ok">MakeMKV accepted the key.</p>}
    </form>
  );
}
