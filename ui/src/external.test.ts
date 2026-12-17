import assert from "node:assert/strict";
import { test } from "node:test";
import { externalLinkEdge, isHttpUrl } from "./external.ts";

test("only http and https URLs with a host pass", () => {
  assert.equal(isHttpUrl("https://example.com/path"), true);
  assert.equal(isHttpUrl("http://example.com"), true);
  assert.equal(isHttpUrl("javascript:alert(1)"), false);
  assert.equal(isHttpUrl("file:///etc/passwd"), false);
  assert.equal(isHttpUrl("ms-msdt:/id"), false);
  assert.equal(isHttpUrl("https://"), false);
  assert.equal(isHttpUrl("not a url"), false);
  assert.equal(isHttpUrl(""), false);
});

test("an open dialog is never overwritten by a later request", () => {
  const shown = { kind: "external", url: "https://example.com/first" };
  const later = { kind: "external", url: "https://evil.example/second" };
  assert.equal(externalLinkEdge(shown, later), shown);
  const otherDialog = { kind: "kick", url: "" };
  assert.equal(externalLinkEdge(otherDialog, later), otherDialog);
});

test("a request opens only when nothing is shown and scheme is http(s)", () => {
  const incoming = { kind: "external", url: "https://example.com/a" };
  assert.equal(externalLinkEdge(null, incoming), incoming);
  assert.equal(
    externalLinkEdge(null, { kind: "external", url: "file:///tmp/x" }),
    null,
  );
});
