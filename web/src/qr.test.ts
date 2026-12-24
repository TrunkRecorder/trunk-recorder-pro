// The QR encoder (qr.ts): published capacities and a published Reed-Solomon vector, then whole codes read
// back the way a scanner would (format bits, unmask, de-interleave, check every block's error correction,
// parse the byte-mode payload). `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { byteCapacity, ECC_TABLES, gfMul, QrCode, rawDataModules, reedSolomon, type Ecc } from "./qr.ts";

test("Capacities match the QR standard's byte-mode table", () => {
  const m = [14, 26, 42, 62, 84, 106, 122, 152, 180, 213];
  const l = [17, 32, 53, 78, 106, 134, 154, 192, 230, 271];
  m.forEach((n, i) => assert.equal(byteCapacity(i + 1, "M"), n, `${i + 1}-M`));
  l.forEach((n, i) => assert.equal(byteCapacity(i + 1, "L"), n, `${i + 1}-L`));
  assert.equal(byteCapacity(40, "L"), 2953);
  assert.equal(byteCapacity(40, "M"), 2331);
  assert.equal(rawDataModules(1), 208);
  assert.equal(rawDataModules(7), 1568);
  assert.equal(rawDataModules(40), 29648);
});

test("Reed-Solomon: the standard's HELLO WORLD codewords (1-M)", () => {
  const data = [32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17];
  assert.deepEqual(reedSolomon(data, 10), [196, 35, 39, 119, 235, 215, 231, 226, 93, 23]);
});

/** Reads `qr` as a scanner does; returns the byte-mode payload, failing if any block's syndromes aren't zero. */
function scan(qr: QrCode): Uint8Array {
  const { size, modules: m, isFunction } = qr;
  // Format bits (first copy), unmasked and checked against the level and mask the code says it has.
  let f = 0;
  const at: [number, number][] = [[8, 0], [8, 1], [8, 2], [8, 3], [8, 4], [8, 5], [8, 7], [8, 8], [7, 8], [5, 8], [4, 8], [3, 8], [2, 8], [1, 8], [0, 8]];
  at.forEach(([x, y], i) => (f |= (m[y][x] ? 1 : 0) << i));
  f ^= 0x5412;
  assert.equal(f >> 13, ECC_TABLES[qr.ecc].format);
  const mask = (f >> 10) & 7;
  assert.equal(mask, qr.mask);
  const invert = [(x: number, y: number) => (x + y) % 2 === 0, (_: number, y: number) => y % 2 === 0, (x: number) => x % 3 === 0, (x: number, y: number) => (x + y) % 3 === 0, (x: number, y: number) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0, (x: number, y: number) => ((x * y) % 2) + ((x * y) % 3) === 0, (x: number, y: number) => (((x * y) % 2) + ((x * y) % 3)) % 2 === 0, (x: number, y: number) => (((x + y) % 2) + ((x * y) % 3)) % 2 === 0][mask];
  const bits: number[] = [];
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let v = 0; v < size; v++) {
      for (let j = 0; j < 2; j++) {
        const x = right - j;
        const y = ((right + 1) & 2) === 0 ? size - 1 - v : v;
        if (!isFunction[y][x]) bits.push(m[y][x] !== invert(x, y) ? 1 : 0);
      }
    }
  }
  const t = ECC_TABLES[qr.ecc];
  const raw = Math.floor(rawDataModules(qr.version) / 8);
  const words = Array.from({ length: raw }, (_, i) => bits.slice(i * 8, i * 8 + 8).reduce((a, b) => (a << 1) | b, 0));
  // De-interleave: the data columns (short blocks one shorter), then the error correction columns.
  const nb = t.blocks[qr.version];
  const eccLen = t.perBlock[qr.version];
  const short = nb - (raw % nb);
  const shortLen = Math.floor(raw / nb);
  const blocks: number[][] = Array.from({ length: nb }, () => []);
  let k = 0;
  for (let i = 0; i < shortLen - eccLen + 1; i++) blocks.forEach((b, j) => (i < shortLen - eccLen || j >= short) && b.push(words[k++]));
  for (let i = 0; i < eccLen; i++) blocks.forEach((b) => b.push(words[k++]));
  assert.equal(k, raw);
  // A block is intact when it evaluates to zero at every root of the generator, 2^0 .. 2^(eccLen-1).
  for (const b of blocks) {
    let root = 1;
    for (let r = 0; r < eccLen; r++) {
      assert.equal(b.reduce((acc, c) => gfMul(acc, root) ^ c, 0), 0, "block syndrome");
      root = gfMul(root, 2);
    }
  }
  const data = blocks.flatMap((b) => b.slice(0, b.length - eccLen));
  const bytes: number[] = [];
  const lenBits = qr.version <= 9 ? 8 : 16;
  const stream = data.flatMap((w) => [7, 6, 5, 4, 3, 2, 1, 0].map((i) => (w >> i) & 1));
  const take = (n: number, from: number) => stream.slice(from, from + n).reduce((a, b) => (a << 1) | b, 0);
  assert.equal(take(4, 0), 0b0100, "byte mode");
  const len = take(lenBits, 4);
  for (let i = 0; i < len; i++) bytes.push(take(8, 4 + lenBits + i * 8));
  return Uint8Array.from(bytes);
}

test("Codes of every size read back as what was encoded", () => {
  const cases: [string, Ecc][] = [["A", "M"], ["hello", "L"], ["trp://pair?url=http%3A%2F%2F192.168.1.186%3A8080&token=trp_" + "ab12".repeat(16) + "&name=Joe%27s%20iPhone", "M"], ["é".repeat(120), "M"], ["x".repeat(300), "M"], ["y".repeat(900), "L"], ["z".repeat(2331), "M"]];
  for (const [text, ecc] of cases) {
    const qr = QrCode.encodeText(text, ecc)!;
    assert.ok(qr, text.slice(0, 20));
    assert.equal(qr.size, qr.version * 4 + 17);
    assert.equal(new TextDecoder().decode(scan(qr)), text);
  }
});

test("The smallest version that holds the data is used; too much for any is null", () => {
  assert.equal(QrCode.encodeText("x".repeat(14))!.version, 1);
  assert.equal(QrCode.encodeText("x".repeat(15))!.version, 2);
  assert.equal(QrCode.encodeText("x".repeat(2331))!.version, 40);
  assert.equal(QrCode.encodeText("x".repeat(2331))!.ecc, "M");
  assert.equal(QrCode.encodeText("x".repeat(2332))!.ecc, "L");
  assert.equal(QrCode.encodeText("x".repeat(2954)), null);
});

test("The fixed patterns: finders, timing, the always-dark module", () => {
  const qr = QrCode.encodeText("hello")!;
  const s = qr.size;
  for (const [x, y] of [[0, 0], [s - 7, 0], [0, s - 7]]) {
    assert.ok(qr.modules[y][x] && qr.modules[y + 6][x + 6] && qr.modules[y + 3][x + 3]);
    assert.ok(!qr.modules[y + 1][x + 1] && !qr.modules[y + 1][x + 5]);
  }
  for (let i = 8; i < s - 8; i++) assert.equal(qr.modules[6][i], i % 2 === 0);
  assert.ok(qr.modules[s - 8][8]);
});
