// SPDX-License-Identifier: AGPL-3.0-or-later

const UNITS = ["B", "KiB", "MiB", "GiB", "TiB"];

export function bytes(count: number): string {
  let amount = count;
  let unit = 0;
  while (amount >= 1024 && unit < UNITS.length - 1) {
    amount /= 1024;
    unit += 1;
  }
  const digits = unit === 0 || amount >= 100 ? 0 : 1;
  return `${amount.toFixed(digits)} ${UNITS[unit]}`;
}

// Times are shown in UTC, as the server counts them: a deadline reads the
// same on every device and in the export's index.
export function utc(unixSeconds: number): string {
  const date = new Date(unixSeconds * 1000);
  if (Number.isNaN(date.getTime())) return "?";
  return `${date.toISOString().slice(0, 16).replace("T", " ")} UTC`;
}

export function modified(nanoseconds: string): string {
  try {
    return utc(Number(BigInt(nanoseconds) / 1_000_000_000n));
  } catch {
    return "?";
  }
}

/** The server's `YYYY-MM-DD hh:mm:ss.ffffff`, to the minute. */
export function received(serverTime: string): string {
  return `${serverTime.slice(0, 16)} UTC`;
}

// A name from a backup may hold a line break or another control character.
// Each is shown as its picture (U+2400 and on), so the name stays one line
// and nothing in it is invisible.
export function shown(name: string): string {
  return name.replace(/[\u0000-\u001f\u007f]/g, (character) =>
    character === "\u007f" ? "␡" : String.fromCharCode(0x2400 + character.charCodeAt(0)),
  );
}

/** A name a browser saves a download under. */
export function fileName(name: string): string {
  const safe = name.replace(/[\u0000-\u001f\u007f/\\]/g, "_").trim();
  return safe === "" || safe === "." || safe === ".." ? "file" : safe;
}
