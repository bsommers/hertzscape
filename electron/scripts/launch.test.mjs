// Unit tests for the dev launcher's sandbox preflight (`npm run test:launch`).
import assert from "node:assert/strict";
import test from "node:test";
import { PROFILE_NAME, sandboxProblem } from "./launch.mjs";

const BIN = "/x/node_modules/electron/dist/electron";
const HELPER = "/x/node_modules/electron/dist/chrome-sandbox";

function host({ platform = "linux", restrict = "1", profile = false, helper = { uid: 1000, mode: 0o100755 } } = {}) {
  return {
    platform,
    bin: BIN,
    readFile: (p) => {
      assert.equal(p, "/proc/sys/kernel/apparmor_restrict_unprivileged_userns");
      if (restrict === null) throw new Error("ENOENT");
      return `${restrict}\n`;
    },
    exists: (p) => profile && p === `/etc/apparmor.d/${PROFILE_NAME}`,
    stat: (p) => {
      assert.equal(p, HELPER);
      if (!helper) throw new Error("ENOENT");
      return helper;
    },
  };
}

test("restricted userns + user-owned helper is reported", () => {
  assert.deepEqual(sandboxProblem(host()), { helper: HELPER, bin: BIN });
});

test("missing helper is reported", () => {
  assert.deepEqual(sandboxProblem(host({ helper: null })), { helper: HELPER, bin: BIN });
});

test("root-owned setuid helper is fine", () => {
  assert.equal(sandboxProblem(host({ helper: { uid: 0, mode: 0o104755 } })), null);
});

test("root-owned helper without setuid bit is reported", () => {
  assert.notEqual(sandboxProblem(host({ helper: { uid: 0, mode: 0o100755 } })), null);
});

test("installed AppArmor profile is fine", () => {
  assert.equal(sandboxProblem(host({ profile: true })), null);
});

test("unrestricted userns is fine", () => {
  assert.equal(sandboxProblem(host({ restrict: "0" })), null);
});

test("no AppArmor sysctl is fine", () => {
  assert.equal(sandboxProblem(host({ restrict: null })), null);
});

test("non-Linux skips the check", () => {
  assert.equal(sandboxProblem(host({ platform: "darwin" })), null);
});
