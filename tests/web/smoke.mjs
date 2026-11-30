#!/usr/bin/env node
// Browser smoke test for the web app in `web/`.
//
// It drives the real app in headless Chrome: load, preview, scan badge,
// permalink restore, attack links, PNG download, logo upload, docs page.
// Every check runs even if an earlier one failed, and the exit status is
// non-zero when any of them failed.
//
// Prerequisites:
//   - the WebAssembly package built into `web/pkg`  (`just build-wasm`)
//   - `npm ci` in this directory
//   - Google Chrome installed (the test falls back to Playwright's Chromium)
//
// Run:  node tests/web/smoke.mjs

import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const repoRoot = resolve(fileURLToPath(new URL("../..", import.meta.url)));
const webRoot = join(repoRoot, "web");
const logoFixture = join(repoRoot, "crates", "qrkit", "tests", "fixtures", "logo.png");

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/** Assert `condition`; otherwise throw a message that includes what was found. */
function expect(condition, message, found) {
  if (condition) return;
  throw new Error(found === undefined ? message : `${message}: found ${JSON.stringify(found)}`);
}

/** Serve `web/` on an ephemeral port. Nothing is cached. */
async function serve() {
  const types = {
    ".html": "text/html; charset=utf-8",
    ".js": "text/javascript",
    ".css": "text/css",
    ".wasm": "application/wasm",
    ".json": "application/json",
    ".png": "image/png",
  };
  const server = createServer(async (request, response) => {
    try {
      const { pathname } = new URL(request.url, "http://localhost");
      const file = join(webRoot, pathname.endsWith("/") ? `${pathname}index.html` : pathname);
      if (!file.startsWith(webRoot)) {
        response.writeHead(403).end();
        return;
      }
      const body = await readFile(file);
      response.writeHead(200, {
        "content-type": types[extname(file)] ?? "application/octet-stream",
        "cache-control": "no-store",
      });
      response.end(body);
    } catch {
      response.writeHead(404, { "content-type": "text/plain" }).end("not found");
    }
  });
  await new Promise((ready) => server.listen(0, "127.0.0.1", ready));
  return { server, origin: `http://127.0.0.1:${server.address().port}` };
}

async function launch() {
  try {
    return await chromium.launch({ headless: true, channel: "chrome" });
  } catch (chromeError) {
    try {
      return await chromium.launch({ headless: true });
    } catch {
      throw new Error(
        `could not start a browser. Install Google Chrome, or run "npx playwright-core install chromium".\n${chromeError.message}`,
      );
    }
  }
}

/**
 * A tab in its own browser context, so nothing carries over between checks.
 * Collects every error the page reports, policy violations included.
 */
async function open(browser, url) {
  const context = await browser.newContext({ acceptDownloads: true });
  const page = await context.newPage();
  const errors = [];
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  page.on("pageerror", (error) => errors.push(String(error)));
  await page.goto(url, { waitUntil: "load" });
  return {
    page,
    /** Close the context and return the errors the page reported. */
    close: async () => {
      await context.close();
      return errors;
    },
  };
}

/**
 * Run one check on a fresh tab. The check fails if it throws or if the page
 * reported an error; a failure inside the check is not hidden by the latter.
 */
async function withTab(browser, url, run) {
  const tab = await open(browser, url);
  let failure;
  let detail;
  try {
    detail = await run(tab.page);
  } catch (error) {
    failure = error;
  }
  const errors = await tab.close();
  if (failure) throw failure;
  expect(errors.length === 0, "the page reported errors", errors);
  return detail;
}

const results = [];

async function check(name, run) {
  try {
    const detail = await run();
    results.push({ name, ok: true });
    console.log(`ok    ${name}${detail ? `  (${detail})` : ""}`);
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    results.push({ name, ok: false });
    console.log(`FAIL  ${name}\n        ${reason.split("\n").join("\n        ")}`);
  }
}

/** Wait until the preview shows a code that the scan badge has accepted. */
async function settled(page) {
  await page.waitForFunction(
    () => document.querySelectorAll("#qr svg path").length > 50,
    null,
    { timeout: 20000 },
  );
  await page.waitForFunction(
    () => document.querySelector("#scan-badge")?.classList.contains("ok"),
    null,
    { timeout: 20000 },
  );
}

/** The matrix size shown in the info badge, e.g. 25 for "v2 · 25×25 · ECC Q". */
async function matrixSize(page) {
  const info = (await page.locator("#info-badge").textContent()).trim();
  const match = /^v\d+ · (\d+)×\d+ · ECC [LMQH]$/.exec(info);
  expect(match, "the info badge does not describe the symbol", info);
  return Number(match[1]);
}

/** The URL of a permalink for a configuration. */
function permalink(origin, config) {
  return `${origin}/#${encodeURIComponent(JSON.stringify(config))}`;
}

/** An `<img>` that plants a marker on the page if its handler runs. */
const probe = (name) => `<img src=__${name} onerror="document.body.dataset.pwned='${name}'">`;

const input = (page, selector) => page.locator(selector).inputValue();

// ---------------------------------------------------------------------------
// Checks
// ---------------------------------------------------------------------------

async function runChecks(browser, origin) {
  // One tab for the checks that build on each other.
  const app = await open(browser, `${origin}/`);

  await check("the app draws a code", async () => {
    await settled(app.page);
    return `${await app.page.locator("#qr svg path").count()} paths`;
  });

  await check("the scan badge reports a clean decode", async () => {
    await settled(app.page);
    const badge = (await app.page.locator("#scan-badge").textContent()).trim();
    expect(badge.includes("scans cleanly"), "the default code did not decode", badge);
  });

  await check("the info badge describes the symbol", async () => {
    await settled(app.page);
    return `matrix ${await matrixSize(app.page)}`;
  });

  await check("stylesheets are applied", async () => {
    const display = await app.page
      .locator("header nav")
      .evaluate((element) => getComputedStyle(element).display);
    expect(display === "flex", "the stylesheet did not apply", display);
  });

  await check("every content type has its own form", async () => {
    const types = await app.page
      .locator("#type option")
      .evaluateAll((options) => options.map((option) => option.value));
    expect(types.length === 9, "expected nine content types", types);
    for (const type of types) {
      await app.page.selectOption("#type", type);
      const fields = await app.page
        .locator("#content-form [data-field]")
        .evaluateAll((elements) => elements.map((element) => element.dataset.field));
      expect(fields.length > 0, `no fields for content type ${type}`);
      if (type === "wifi") {
        const wanted = ["ssid", "password", "encryption", "hidden"];
        expect(
          wanted.every((field) => fields.includes(field)),
          "the WiFi form is missing fields",
          fields,
        );
      }
    }
    return types.join(", ");
  });

  await check("an invalid value is reported as text, never as markup", async () => {
    const page = app.page;
    await page.selectOption("#type", "calendar");
    await page.fill("#content-form [data-field='title']", "Meeting");
    await page.fill("#content-form [data-field='end_utc']", "20261201T210000Z");
    // A value the library rejects by quoting it back.
    await page.fill("#content-form [data-field='start_utc']", probe("typed"));
    await page.locator("#warnings .error").waitFor();
    expect((await page.locator("#warnings img").count()) === 0, "the rejected value became an element");
    expect(
      (await page.evaluate(() => document.body.dataset.pwned ?? null)) === null,
      "the rejected value's event handler ran",
    );
    const message = await page.locator("#warnings .error").textContent();
    expect(message.includes("<img"), "the message does not show what was rejected", message);
  });

  await check("the ECC and margin controls change the code", async () => {
    const page = app.page;
    await page.selectOption("#type", "url");
    await page.fill("#content-form [data-field='url']", "example.com/controls");
    await settled(page);
    // The quiet zone is the margin on each side of the matrix.
    const box = () => page.locator("#qr svg").getAttribute("viewBox");
    expect((await box()) === `0 0 ${(await matrixSize(page)) + 8} ${(await matrixSize(page)) + 8}`, "default margin should be 4");

    await page.selectOption("#ecc", "high");
    await page.waitForFunction(
      () => document.querySelector("#info-badge")?.textContent?.trim().endsWith("ECC H"),
    );
    // A higher level holds less data, so the symbol may have grown: read its
    // new size rather than assume the old one.
    const high = await matrixSize(page);
    expect((await box()) === `0 0 ${high + 8} ${high + 8}`, "margin should still be 4");

    await page.fill("#margin", "2");
    await page.waitForFunction((expected) => document.querySelector("#qr svg")?.getAttribute("viewBox") === expected, `0 0 ${high + 4} ${high + 4}`);
    return `ECC H, matrix ${high}, margin 2`;
  });

  await check("a permalink restores the code after a real reload", async () => {
    const page = app.page;
    await page.locator("#presets button", { hasText: /^ocean$/ }).click();
    await settled(page);
    const url = page.url();
    expect(url.includes("#"), "the address was not updated with the configuration");
    // A new context: nothing survives from the page that built the link.
    await withTab(browser, url, async (restored) => {
      await settled(restored);
      expect((await input(restored, "#type")) === "url", "content type not restored");
      expect(
        (await input(restored, "#content-form [data-field='url']")) === "example.com/controls",
        "content not restored",
      );
      expect((await input(restored, "#ecc")) === "high", "ECC not restored");
      expect((await input(restored, "#margin")) === "2", "margin not restored");
      expect((await input(restored, "#fg")) === "#0d47a1", "preset colour not restored");
      expect((await input(restored, "#shape")) === "rounded", "preset shape not restored");
      const size = await matrixSize(restored);
      const box = await restored.locator("#qr svg").getAttribute("viewBox");
      expect(box === `0 0 ${size + 4} ${size + 4}`, "quiet zone does not match the margin", box);
    });
  });

  await check("attack links stay inert", async () => {
    const attacks = {
      "an email address": { content: { type: "email", to: `${probe("email")}@x` }, style: {} },
      "a calendar start time": {
        content: { type: "calendar", title: "t", start_utc: probe("start"), end_utc: "20261201T210000Z" },
        style: {},
      },
      "a calendar end time": {
        content: { type: "calendar", title: "t", start_utc: "20261201T180000Z", end_utc: probe("end") },
        style: {},
      },
      "a style colour": { content: { type: "text", text: "hi" }, style: { fg: probe("colour") } },
      "a field value": { content: { type: "text", text: probe("text") }, style: {} },
    };
    for (const [what, config] of Object.entries(attacks)) {
      await withTab(browser, permalink(origin, config), async (page) => {
        await page.waitForTimeout(1500); // long enough for a handler to fire
        const pwned = await page.evaluate(() => document.body.dataset.pwned ?? null);
        expect(pwned === null, `the link with ${what} ran script`, pwned);
        expect((await page.locator("#warnings img").count()) === 0, `the link with ${what} injected an element`);
      });
    }
    return `${Object.keys(attacks).length} links`;
  });

  await check("a malformed link falls back to defaults", async () => {
    await withTab(browser, `${origin}/#%E0%A4%A`, async (page) => {
      await settled(page);
      expect((await input(page, "#type")) === "text", "did not fall back to the default content type");
    });
  });

  await check("a link naming something that is not a content type falls back to defaults", async () => {
    // Keys every object has: a plain lookup would find them and hand the
    // app something that is not a form definition.
    const links = ["constructor", "__proto__", "toString"].map(
      (type) => permalink(origin, { content: { type, text: "hi" }, style: {} }),
    );
    for (const link of links) {
      await withTab(browser, link, async (page) => {
        await settled(page);
        expect((await input(page, "#type")) === "text", "did not fall back to the default content type");
        expect((await page.locator("#warnings .error").count()) === 0, "an error was shown for it");
      });
    }
    return `${links.length} links`;
  });

  await check("an empty number field is reported in plain words", async () => {
    await withTab(browser, `${origin}/`, async (page) => {
      await page.selectOption("#type", "geo");
      await page.fill('[data-field="lat"]', "");
      await page.locator("#warnings .error").waitFor();
      const message = (await page.locator("#warnings .error").textContent()).trim();
      expect(message === "Latitude must be a number", "the message is", message);
    });
  });

  await check("the email field takes several addresses", async () => {
    // An email input is invalid, to the browser, with a comma-separated
    // list in it, unless it is marked as taking several.
    await withTab(browser, `${origin}/`, async (page) => {
      await page.selectOption("#type", "email");
      const several = await page.evaluate(() => document.querySelector('[data-field="to"]').multiple);
      expect(several, "the To field is not marked as taking several addresses");
      await page.fill('[data-field="to"]', "ada@example.com, grace@example.org");
      await settled(page);
      expect(await page.evaluate(() => document.querySelector('[data-field="to"]').validity.valid), "the browser calls two addresses invalid");
    });
  });

  await check("the WiFi password is an ordinary text field", async () => {
    await withTab(browser, `${origin}/`, async (page) => {
      await page.selectOption("#type", "wifi");
      const type = await page.getAttribute('[data-field="password"]', "type");
      expect(type === "text", "the password field's type is", type);
    });
  });

  await check("the PNG download is a valid image at the requested resolution", async () => {
    const page = app.page;
    const size = await matrixSize(page);
    await page.selectOption("#dl-format", "png");
    const [download] = await Promise.all([page.waitForEvent("download"), page.click("#dl-btn")]);
    const name = download.suggestedFilename();
    expect(name.endsWith(".png"), "unexpected download name", name);
    const file = await readFile(await download.path());
    const signature = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    expect(file.subarray(0, 8).equals(signature), "not a PNG");
    const width = file.readUInt32BE(16);
    const height = file.readUInt32BE(20);
    expect(width === height, "the image is not square", [width, height]);
    // The margin is 2 here and the resolution is the default 24 px per module.
    expect(width === (size + 4) * 24, "unexpected image size", [width, height]);
    return `${name}, ${width}x${height}`;
  });

  await check("the app reported no errors", async () => {
    const errors = await app.close();
    expect(errors.length === 0, "the app reported errors", errors);
  });

  await check("a logo appears, raises error correction, and can be removed", async () => {
    await withTab(browser, `${origin}/`, async (page) => {
      await settled(page);
      const info = () => page.locator("#info-badge").textContent();
      expect((await info()).trim().endsWith("ECC Q"), "expected the default error correction level");
      expect(!(await page.locator("#logo-clear").isVisible()), "Clear logo shown without a logo");

      await page.setInputFiles("#logo", logoFixture);
      await page.locator("#qr svg image").waitFor();
      const href = await page.locator("#qr svg image").getAttribute("href");
      expect(href.startsWith("data:image/png;base64,"), "the logo is not embedded", href);
      expect((await info()).trim().endsWith("ECC H"), "a logo must force ECC H");
      expect(await page.locator("#logo-clear").isVisible(), "Clear logo is not shown");
      await settled(page);

      await page.click("#logo-clear");
      await page.locator("#qr svg image").waitFor({ state: "detached" });
      expect(!(await page.locator("#logo-clear").isVisible()), "Clear logo is still shown");
      expect((await info()).trim().endsWith("ECC Q"), "error correction did not revert");
      await settled(page);
    });
  });

  await check("the docs page is styled and links back", async () => {
    const sections = await withTab(browser, `${origin}/docs.html`, async (page) => {
      const width = await page
        .locator("main.docs")
        .evaluate((element) => getComputedStyle(element).maxWidth);
      expect(width !== "none" && width !== "0px", "the docs stylesheet did not apply", width);
      const sections = await page.locator("main.docs h2[id]").count();
      expect(sections >= 5, "the docs page is missing sections", sections);
      expect(
        (await page.locator('header nav a[href="index.html"]').count()) === 1,
        "no link back to the generator",
      );
      return sections;
    });
    return `${sections} sections`;
  });
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

async function main() {
  try {
    await readFile(join(webRoot, "pkg", "qrkit_wasm.js"));
  } catch {
    throw new Error("web/pkg/qrkit_wasm.js is missing: build it first with `just build-wasm`");
  }
  const { server, origin } = await serve();
  const browser = await launch();
  try {
    await runChecks(browser, origin);
  } finally {
    await browser.close();
    server.close();
  }
}

try {
  await main();
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
}

const failed = results.filter((result) => !result.ok);
console.log(`\n${results.length - failed.length} passed, ${failed.length} failed`);
if (failed.length > 0) {
  process.exitCode = 1;
}
