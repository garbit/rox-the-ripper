import { useEffect, useState } from "react";
import { Icon } from "../components/Icon";
import { Page } from "../components/ui";
import { useApp } from "../lib/store";

export function About() {
  const { backend } = useApp();
  const [version, setVersion] = useState<string | null>(null);
  useEffect(() => {
    backend.appVersion().then(setVersion, () => undefined);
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
            <h2>Rox the Ripper</h2>
            <p className="muted">{version ? `Version ${version}` : " "}</p>
          </div>
        </div>

        <p>
          Feed it DVDs; get a tidy Jellyfin library. Rox rips each disc with your copy of MakeMKV, works out
          which film it is, and files it under the name Jellyfin expects.
        </p>

        <section>
          <h3>Copying discs and the law</h3>
          <p>
            Rox contains no decryption code. It drives your own installation of{" "}
            {link("MakeMKV", "https://www.makemkv.com")}, which is separate software with its own licence.
            Whether you may copy a disc you own depends on where you live; that is yours to check.
          </p>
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
          <p>Rox the Ripper is open-source software under the MIT licence. It collects nothing about you or your discs.</p>
        </section>
      </div>
    </Page>
  );
}
