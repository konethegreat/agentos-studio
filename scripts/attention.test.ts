import { test } from "node:test";
import assert from "node:assert/strict";
import { attentionItems } from "../src/lib/attention.ts";
import type { Component, HermesStatus, StackStatus } from "../src/lib/api.ts";

function component(over: Partial<Component>): Component {
  return {
    id: "check",
    label: "Check",
    pillar: 1,
    ok: true,
    detail: "ok",
    action: "Re-check",
    optional: false,
    ...over,
  };
}

function stack(components: Component[]): StackStatus {
  const pillars = [1, 2, 3, 4, 5, 6].map((number) => ({
    number,
    title: `Pillar ${number}`,
    ok: components.filter((c) => c.pillar === number).every((c) => c.ok || c.optional),
  }));
  return {
    components,
    pillars,
    connected: pillars.filter((p) => p.ok).length,
    total: 6,
    vault: "vault",
    studio_binary: "studio.exe",
    checked_at: "2026-12-20T12:00:00+02:00",
  };
}

function hermes(over: Partial<HermesStatus> = {}): HermesStatus {
  return {
    installed: true,
    config_ok: true,
    ...over,
  } as HermesStatus;
}

test("a required failing component is the single attention item behind the top-bar count", () => {
  const s = stack([
    component({ id: "claude-auth", label: "Claude subscription login", ok: false, detail: "Not signed in" }),
    component({ id: "notion", label: "Notion MCP", pillar: 4, ok: false, optional: true, detail: "Not configured" }),
    component({ id: "hermes", label: "Hermes Agent", pillar: 2 }),
  ]);
  const items = attentionItems(s, hermes());
  assert.equal(items.length, 1);
  assert.equal(items[0].key, "claude-auth");
  assert.equal(items[0].label, "Claude subscription login");
  assert.equal(items[0].detail, "Not signed in");
  assert.equal(items[0].pillar, "Pillar 1");
  assert.equal(items[0].fix, "setup");
});

test("optional failures and an all-clear stack produce no attention items", () => {
  const s = stack([component({ id: "notion", optional: true, ok: false })]);
  assert.deepEqual(attentionItems(s, hermes()), []);
});

test("an unreadable Hermes config adds one item when the stack has no Hermes failure", () => {
  const s = stack([component({ id: "hermes", label: "Hermes Agent", pillar: 2 })]);
  const items = attentionItems(s, hermes({ config_ok: false, error: "config.yaml is invalid" }));
  assert.equal(items.length, 1);
  assert.equal(items[0].key, "hermes-config");
  assert.equal(items[0].detail, "config.yaml is invalid");
});

test("a missing Hermes is counted once, not once per source", () => {
  const s = stack([
    component({ id: "hermes", label: "Hermes Agent", pillar: 2, ok: false, detail: "not installed" }),
    component({ id: "hermes-model", label: "Hermes model", pillar: 2, ok: false, detail: "No default model" }),
  ]);
  const items = attentionItems(s, hermes({ installed: false }));
  assert.deepEqual(
    items.map((i) => i.key),
    ["hermes", "hermes-model"],
  );
});
