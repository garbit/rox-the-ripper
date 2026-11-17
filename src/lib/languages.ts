// The languages offered for "My language": a language and the country whose
// spelling and titles TMDB should use. Only languages RoxTheRipper can match
// to a disc's audio and subtitle tracks (see crates/rox-core/src/makemkv/
// selection.rs) are listed.

const TAGS = [
  "af-ZA", "ar-AE", "ar-SA", "bg-BG", "bn-BD", "ca-ES", "cs-CZ", "cy-GB", "da-DK",
  "de-AT", "de-CH", "de-DE", "el-GR", "en-AU", "en-CA", "en-GB", "en-IE", "en-NZ",
  "en-US", "es-ES", "es-MX", "et-EE", "eu-ES", "fa-IR", "fi-FI", "fr-CA", "fr-FR",
  "ga-IE", "gu-IN", "he-IL", "hi-IN", "hr-HR", "hu-HU", "hy-AM", "id-ID", "is-IS",
  "it-IT", "ja-JP", "ka-GE", "kn-IN", "ko-KR", "lt-LT", "lv-LV", "mk-MK", "ml-IN",
  "mr-IN", "ms-MY", "nb-NO", "nl-BE", "nl-NL", "pa-IN", "pl-PL", "pt-BR", "pt-PT",
  "ro-RO", "ru-RU", "sk-SK", "sl-SI", "sq-AL", "sr-RS", "sv-SE", "sw-KE", "ta-IN",
  "te-IN", "th-TH", "tl-PH", "tr-TR", "uk-UA", "ur-PK", "vi-VN", "zh-CN", "zh-HK",
  "zh-TW",
];

export interface LanguageOption {
  tag: string;
  label: string;
}

/** A tag in words, like "English (United Kingdom)", in the reader's own language. */
export function languageName(tag: string): string {
  try {
    const [language, region] = tag.split("-");
    const languages = new Intl.DisplayNames(undefined, { type: "language", languageDisplay: "standard" });
    const regions = new Intl.DisplayNames(undefined, { type: "region" });
    const name = languages.of(language ?? tag) ?? tag;
    return region ? `${name} (${regions.of(region) ?? region})` : name;
  } catch {
    return tag;
  }
}

/**
 * Every offered language, in alphabetical order by name. `current` is added
 * if it isn't one of them (set by hand in the settings file, say), so the
 * list always shows what is saved.
 */
export function languageOptions(current: string): LanguageOption[] {
  const tags = TAGS.includes(current) || !current ? TAGS : [...TAGS, current];
  return tags
    .map((tag) => ({ tag, label: languageName(tag) }))
    .sort((a, b) => a.label.localeCompare(b.label));
}
