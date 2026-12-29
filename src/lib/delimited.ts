const DELIMITERS = [",", "\t", ";", "|"];

/** The separator that occurs most often in the first line, outside of quotes. */
function detectDelimiter(text: string): string {
  const firstLine = text.slice(0, text.search(/\r?\n|$/)).replace(/"[^"]*"/g, "");
  const count = (delimiter: string) => firstLine.split(delimiter).length;
  return DELIMITERS.reduce((best, next) => (count(next) > count(best) ? next : best));
}

/** Rows of a CSV or TSV file, at most `maxRows`. Quoted fields may span lines. */
export function parseDelimited(text: string, maxRows: number): string[][] {
  const delimiter = detectDelimiter(text);
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let quoted = false;

  const endRow = () => {
    row.push(field);
    // A blank line is no row, but an empty field in a real row counts.
    if (row.length > 1 || field !== "") rows.push(row);
    row = [];
    field = "";
  };

  for (let i = 0; i < text.length && rows.length < maxRows; i++) {
    const char = text[i];
    if (quoted) {
      if (char !== '"') field += char;
      else if (text[i + 1] === '"') field += text[i++];
      else quoted = false;
    } else if (char === '"' && field === "") {
      quoted = true;
    } else if (char === delimiter) {
      row.push(field);
      field = "";
    } else if (char === "\n") {
      endRow();
    } else if (char !== "\r") {
      field += char;
    }
  }
  if (rows.length < maxRows) endRow();
  return rows;
}
