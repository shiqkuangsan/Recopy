import { describe, expect, it } from "vitest";
import { highlight } from "../highlight";

describe("highlight", () => {
  it("knows languages by extension and by bare file name", () => {
    expect(highlight("const a = 1;", "a.ts")).toContain("hljs-keyword");
    expect(highlight("FROM node:22", "Dockerfile")).toContain("hljs-keyword");
    expect(highlight("KEY=value", ".env")).toContain("hljs-");
  });

  it("escapes the source and leaves unknown files alone", () => {
    expect(highlight("<img src=x onerror=alert(1)>", "a.ts")).not.toContain("<img");
    expect(highlight("hello", "notes.txt")).toBeNull();
    expect(highlight("hello", "noext")).toBeNull();
  });
});
