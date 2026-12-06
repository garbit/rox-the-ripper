/**
 * Forgiving title search: finds "Jarhead" from "jarhed", "Amélie" from
 * "amelie" and "Spider-Man" from "spiderman", without matching everything.
 */

/** Lower case, accents off, punctuation as spaces: `Spider-Man: Homecoming` → `spider man homecoming`. */
export function normalise(text: string): string {
  return text
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/['’]/g, "")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim();
}

/**
 * Levenshtein distance: how many letters must be added, removed or changed
 * to turn `a` into `b`, with two neighbouring letters swapped ("saftey")
 * counting as one slip, not two. With `prefix`, `b` need only start with
 * what `a` becomes: "born" is one letter from "bourne" ("bourn"), so a word
 * still being typed is measured fairly. Stops counting past `max` and
 * returns `max + 1`.
 */
export function distance(a: string, b: string, max = Infinity, prefix = false): number {
  if (!prefix && Math.abs(a.length - b.length) > max) return max + 1;
  let before: number[] = [];
  let previous = Array.from({ length: b.length + 1 }, (_, i) => i);
  for (let i = 1; i <= a.length; i++) {
    const row = [i];
    let best = i;
    for (let j = 1; j <= b.length; j++) {
      const cost = a[i - 1] === b[j - 1] ? 0 : 1;
      let value = Math.min(previous[j]! + 1, row[j - 1]! + 1, previous[j - 1]! + cost);
      if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) {
        value = Math.min(value, before[j - 2]! + 1);
      }
      row.push(value);
      best = Math.min(best, value);
    }
    if (best > max) return max + 1;
    before = previous;
    previous = row;
  }
  // All of `a` against all of `b`, or against the closest start of `b`.
  return prefix ? Math.min(...previous) : previous[b.length]!;
}

/**
 * Typos allowed in a word of this length: none in short words, where one
 * changes the word. `slack` adds one more to words of three letters or
 * longer, for when nothing matches at the strict count.
 */
function allowance(length: number, slack: number): number {
  const strict = length <= 3 ? 0 : length <= 6 ? 1 : 2;
  return length >= 3 ? strict + slack : strict;
}

/**
 * How far one typed word is from the nearest word of the title, or null when
 * none is close enough. The last word typed may be unfinished, so it is
 * measured against the start of each word.
 */
function wordDistance(typed: string, words: string[], unfinished: boolean, slack: number): number | null {
  const max = allowance(typed.length, slack);
  let best: number | null = null;
  for (const word of words) {
    if (word.startsWith(typed)) return 0;
    const d = distance(typed, word, max, unfinished);
    if (d > max) continue;
    // Between words equally far off, the one that starts as typed is the
    // likelier: "bor" is nearer "bourne" than "burgundy". Worth under one typo.
    let same = 0;
    while (same < typed.length && typed[same] === word[same]) same++;
    const score = d + 0.5 * (1 - same / typed.length);
    if (best == null || score < best) best = score;
  }
  return best;
}

/**
 * How well `query` fits `title`: 0 for the words as typed, about 1 more for
 * each typo, null for no match. `query` is expected already normalised.
 */
export function fuzzyScore(query: string, title: string, slack = 0): number | null {
  if (!query) return 0;
  const text = normalise(title);
  if (text.includes(query)) return 0;
  // Words run together or split differently: "spiderman", "lord ofthe rings".
  const squashedQuery = query.replace(/ /g, "");
  const squashedText = text.replace(/ /g, "");
  if (squashedQuery.length > 3 && squashedText.includes(squashedQuery)) return 0;

  const typed = query.split(" ");
  const words = text.split(" ");
  let total = 0;
  for (const [index, word] of typed.entries()) {
    const d = wordDistance(word, words, index === typed.length - 1, slack);
    if (d == null) {
      // Last resort for one long word with typos across a join: "spidermen".
      if (typed.length === 1 && squashedQuery.length > 6) {
        const max = allowance(squashedQuery.length, slack);
        const whole = distance(squashedQuery, squashedText, max, true);
        if (whole <= max) return whole;
      }
      return null;
    }
    total += d;
  }
  return total;
}

/** The best score of `query` against any of `titles`. */
export function bestScore(query: string, titles: string[], slack = 0): number | null {
  let best: number | null = null;
  for (const title of titles) {
    const score = fuzzyScore(query, title, slack);
    if (score != null && (best == null || score < best)) best = score;
    if (best === 0) break;
  }
  return best;
}

/**
 * Scores for every item that matches `query`, by `titlesOf`. Typos are
 * allowed by word length; if nothing matches at that, one more is allowed,
 * so the list does not go blank while a misspelt word is half typed.
 */
export function search<T>(query: string, items: T[], titlesOf: (item: T) => string[]): Map<T, number> {
  for (const slack of [0, 1]) {
    const fits = new Map<T, number>();
    for (const item of items) {
      const score = bestScore(query, titlesOf(item), slack);
      if (score != null) fits.set(item, score);
    }
    if (fits.size > 0 || !query) return fits;
  }
  return new Map();
}
