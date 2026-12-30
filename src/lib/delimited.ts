const DELIMITERS = [",", "\t", ";", "|"];

/** The separator that occurs most often in the first record, outside of quotes. */
function detectDelimiter(text: string): string {
  const counts = DELIMITERS.map(() => 0);
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const char = text[i];
    if (quoted) {
      if (char === '"' && text[i + 1] === '"') i++;
      else if (char === '"') quoted = false;
    } else if (char === '"' && (i === 0 || DELIMITERS.includes(text[i - 1]))) {
      quoted = true;
    } else if (char === "\n" || char === "\r") {
      break;
    } else if (DELIMITERS.includes(char)) {
      counts[DELIMITERS.indexOf(char)]++;
    }
  }
  return DELIMITERS[counts.indexOf(Math.max(...counts))];
}

/** Rows of a CSV or TSV file, at most `maxRows`. Quoted fields may span lines. */
export function parseDelimited(text: string, maxRows: number): string[][] {
  const delimiter = detectDelimiter(text);
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let quoted = false;
  let hadQuotes = false;

  const endRow = () => {
    row.push(field);
    // A blank line is no row, but an empty field in a real row counts.
    if (row.length > 1 || field !== "" || hadQuotes) rows.push(row);
    row = [];
    field = "";
    hadQuotes = false;
  };

  for (let i = 0; i < text.length && rows.length < maxRows; i++) {
    const char = text[i];
    if (quoted) {
      if (char !== '"') field += char;
      else if (text[i + 1] === '"') field += text[i++];
      else quoted = false;
    } else if (char === '"' && field === "") {
      quoted = true;
      hadQuotes = true;
    } else if (char === delimiter) {
      row.push(field);
      field = "";
    } else if (char === "\n" || char === "\r") {
      if (char === "\r" && text[i + 1] === "\n") i++;
      endRow();
    } else {
      field += char;
    }
  }
  if (rows.length < maxRows) endRow();
  return rows;
}
