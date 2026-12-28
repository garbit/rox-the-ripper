import { useEffect, useState } from "react";
import { Icon } from "../components/Icon";
import { Notice } from "../components/LegalGate";
import type { LegalStatus } from "../lib/backend";
import { Page } from "../components/ui";
import { UpdatePanel } from "../components/Updates";
import { useApp } from "../lib/store";

export function About() {
  const { backend } = useApp();
  const [version, setVersion] = useState<string | null>(null);
  const [legal, setLegal] = useState<LegalStatus | null>(null);
  const [licences, setLicences] = useState<string | null>(null);
  useEffect(() => {
    backend.appVersion().then(setVersion, () => undefined);
    backend.legalStatus().then(setLegal, () => undefined);
    backend.licencesFile().then(setLicences, () => undefined);
  }, [backend]);

  const link = (label: string, url: string) => (
    <button type="button" className="link" onClick={() => void backend.openUrl(url)}>
      {label}
      <Icon name="external" size={12} />
    </button>
  );

  return (
    <Page title="About" width="form">
      <div className="about">
        <div className="about__head">
          <span className="brand__mark brand__mark--lg" aria-hidden="true" />
          <div>
            <h2>RoxTheRipper</h2>
            <p className="muted">{version ? `Version ${version}` : " "}</p>
          </div>
        </div>

        <UpdatePanel />

        <p>
          Feed it DVDs and Blu-rays; get a tidy Jellyfin or Plex library. RoxTheRipper rips each disc with your copy
          of MakeMKV, works out which film it is, and files it under the name your media server expects.
        </p>

        <section>
          <h3>Copying discs and the law</h3>
          <p>
            RoxTheRipper is for organising your own media library: making personal copies of discs you own, where the
            law where you live allows it, and filing video files you already have. It must not be used to copy
            discs you do not own, to share or distribute copies, or to infringe anyone's copyright.
          </p>
          <p>
            Copying a disc, even one you own, or getting around its copy protection, is unlawful in some
            countries, including the United Kingdom. Checking that your use is lawful where you live is your
            responsibility alone. Nothing in this app is legal advice.
          </p>
          <p>
            RoxTheRipper contains no code that decrypts discs or gets around copy protection, and no decryption keys. It
            drives your own installation of {link("MakeMKV", "https://www.makemkv.com")}, separate software
            that you licence yourself. RoxTheRipper does not include it; on a Mac it downloads MakeMKV's own
            installer from makemkv.com, and only when you ask. It does not share, upload or stream video.
          </p>
          <p>
            RoxTheRipper is provided as is, without warranty of any kind. Its authors and contributors accept no
            liability for how it is used or for any loss it causes.
          </p>
        </section>

        <section>
          <h3>Legal notice</h3>
          <p>
            {legal?.accepted_at
              ? `You accepted this notice with version ${legal.accepted_version ?? legal.version} on ${new Date(
                  legal.accepted_at * 1000,
                ).toLocaleDateString(undefined, { day: "numeric", month: "long", year: "numeric" })}.`
              : "The full notice you accepted before using RoxTheRipper."}{" "}
            You will be asked to accept it again only if its wording changes.
          </p>
          {legal && (
            <div className="legal__text about__legal" tabIndex={0} aria-label="Legal notice">
              <Notice text={legal.notice} />
            </div>
          )}
        </section>

        <section>
          <h3>Film information</h3>
          <p>
            This product uses the TMDB API but is not endorsed or certified by{" "}
            {link("TMDB", "https://www.themoviedb.org")}. Titles, years, running times and posters come from
            TMDB.
          </p>
        </section>

        <section>
          <h3>Licence</h3>
          <p>
            RoxTheRipper is open-source software under the MIT licence; the legal notice above adds to it.
            It collects nothing about you or your discs. When it looks for a newer version it asks GitHub,
            where its releases are published, and sends nothing else. RoxTheRipper is independent and is not affiliated with or
            endorsed by MakeMKV, Jellyfin, Plex, TMDB or any film studio or rights holder.
          </p>
          <p>
            It is built from open-source components, each used under its own licence.
            {licences && (
              <>
                {" "}
                <button type="button" className="link" onClick={() => void backend.reveal(licences)}>
                  Show the file of their licences
                </button>
              </>
            )}
          </p>
        </section>
      </div>
    </Page>
  );
}
