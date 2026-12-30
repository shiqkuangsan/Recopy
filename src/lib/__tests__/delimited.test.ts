import { describe, expect, it } from "vitest";
import { parseDelimited } from "../delimited";

describe("parseDelimited", () => {
  it("reads quoted fields with separators, quotes and line breaks", () => {
    const csv = 'name,note\r\n"Li, Wei","says ""hi""\nthere"\r\n\r\nA,\r\n';
    expect(parseDelimited(csv, 100)).toEqual([
      ["name", "note"],
      ["Li, Wei", 'says "hi"\nthere'],
      ["A", ""],
    ]);
  });

  it("detects the separator from the first line", () => {
    expect(parseDelimited("a\tb,c\td\n1\t2\t3", 10)).toEqual([
      ["a", "b,c", "d"],
      ["1", "2", "3"],
    ]);
    expect(parseDelimited("a;b\n1,5;2", 10)[1]).toEqual(["1,5", "2"]);
    expect(parseDelimited('"A,,\nB"\tC\n1\t2', 10)).toEqual([
      ["A,,\nB", "C"],
      ["1", "2"],
    ]);
  });

  it("ends records at a lone carriage return, except inside quotes", () => {
    expect(parseDelimited('a,b\r1,"2\r3"\r', 10)).toEqual([
      ["a", "b"],
      ["1", "2\r3"],
    ]);
  });

  it("keeps a record that is one quoted empty field", () => {
    expect(parseDelimited('""\nA\n\nB', 10)).toEqual([[""], ["A"], ["B"]]);
  });

  it("stops at the row limit", () => {
    expect(parseDelimited("a\n".repeat(50), 3)).toHaveLength(3);
    expect(parseDelimited("", 3)).toEqual([]);
  });
});
