/*
 * QR Code generator, after Project Nayuki's "QR Code generator library" (TypeScript), cut down to what
 * pairing needs: byte mode, error correction L and M, versions 1 to 40, the mask picked by penalty score.
 * Original: https://www.nayuki.io/page/qr-code-generator-library
 *
 * Copyright (c) Project Nayuki. (MIT License)
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
 * associated documentation files (the "Software"), to deal in the Software without restriction, including
 * without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the
 * following conditions:
 * - The above copyright notice and this permission notice shall be included in all copies or substantial
 *   portions of the Software.
 * - The Software is provided "as is", without warranty of any kind, express or implied, including but not
 *   limited to the warranties of merchantability, fitness for a particular purpose and noninfringement. In no
 *   event shall the authors or copyright holders be liable for any claim, damages or other liability, whether
 *   in an action of contract, tort or otherwise, arising from, out of or in connection with the Software or
 *   the use or other dealings in the Software.
 */

/** Error correction level: L recovers about 7 % of the code, M about 15 %. */
export type Ecc = "L" | "M";

/** The format bits of each level, and per version (index 0 unused) its error correction codewords per block
 *  and its number of blocks. */
export const ECC_TABLES: Record<Ecc, { format: number; perBlock: number[]; blocks: number[] }> = {
  L: {
    format: 1,
    perBlock: [-1, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
    blocks: [-1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25],
  },
  M: {
    format: 0,
    perBlock: [-1, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28],
    blocks: [-1, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49],
  },
};

/** The modules of version `ver` that carry data and error correction, in bits (all but the fixed patterns). */
export function rawDataModules(ver: number): number {
  let n = (16 * ver + 128) * ver + 64;
  if (ver >= 2) {
    const align = Math.floor(ver / 7) + 2;
    n -= (25 * align - 10) * align - 55;
    if (ver >= 7) n -= 36;
  }
  return n;
}

/** How many data bytes (not codewords: the mode and length take some) version `ver` at `ecc` holds. */
export function byteCapacity(ver: number, ecc: Ecc): number {
  const t = ECC_TABLES[ecc];
  const dataCodewords = Math.floor(rawDataModules(ver) / 8) - t.perBlock[ver] * t.blocks[ver];
  return Math.floor((dataCodewords * 8 - 4 - (ver <= 9 ? 8 : 16)) / 8);
}

/** Multiplication in GF(2^8) with the QR polynomial 0x11D. */
export function gfMul(x: number, y: number): number {
  let z = 0;
  for (let i = 7; i >= 0; i--) {
    z = (z << 1) ^ ((z >>> 7) * 0x11d);
    z ^= ((y >>> i) & 1) * x;
  }
  return z;
}

/** The Reed-Solomon generator polynomial of `degree` (leading 1 left out). */
function divisorOf(degree: number): number[] {
  const out = new Array<number>(degree).fill(0);
  out[degree - 1] = 1;
  let root = 1;
  for (let i = 0; i < degree; i++) {
    for (let j = 0; j < out.length; j++) {
      out[j] = gfMul(out[j], root);
      if (j + 1 < out.length) out[j] ^= out[j + 1];
    }
    root = gfMul(root, 0x02);
  }
  return out;
}

/** The `degree` error correction codewords of `data`. */
export function reedSolomon(data: readonly number[], degree: number): number[] {
  const divisor = divisorOf(degree);
  const out = new Array<number>(degree).fill(0);
  for (const b of data) {
    const factor = b ^ out.shift()!;
    out.push(0);
    divisor.forEach((c, i) => (out[i] ^= gfMul(c, factor)));
  }
  return out;
}

const bit = (x: number, i: number) => ((x >>> i) & 1) !== 0;

/** A QR code: `modules[y][x]` is true for a dark module. */
export class QrCode {
  readonly size: number;
  readonly modules: boolean[][];
  /** Which modules are fixed patterns (finders, timing, format, version), not data. */
  readonly isFunction: boolean[][];
  readonly mask: number;

  private constructor(readonly version: number, readonly ecc: Ecc, codewords: number[]) {
    this.size = version * 4 + 17;
    const grid = () => Array.from({ length: this.size }, () => new Array<boolean>(this.size).fill(false));
    this.modules = grid();
    this.isFunction = grid();
    this.drawFunctions();
    const all = this.addEccAndInterleave(codewords);
    this.drawCodewords(all);
    let best = 0;
    let bestPenalty = Infinity;
    for (let m = 0; m < 8; m++) {
      this.applyMask(m);
      this.drawFormat(m);
      const p = this.penalty();
      if (p < bestPenalty) (best = m), (bestPenalty = p);
      this.applyMask(m); // (XOR again: undone.)
    }
    this.mask = best;
    this.applyMask(best);
    this.drawFormat(best);
  }

  /** `bytes` as a code, the smallest version at `ecc` (L if M won't hold it), or null when even L can't. */
  static encode(bytes: Uint8Array, ecc: Ecc = "M"): QrCode | null {
    for (const level of ecc === "M" ? (["M", "L"] as const) : (["L"] as const)) {
      for (let ver = 1; ver <= 40; ver++) {
        if (bytes.length > byteCapacity(ver, level)) continue;
        const bits: number[] = [];
        const put = (v: number, n: number) => {
          for (let i = n - 1; i >= 0; i--) bits.push((v >>> i) & 1);
        };
        put(0b0100, 4);
        put(bytes.length, ver <= 9 ? 8 : 16);
        for (const b of bytes) put(b, 8);
        const t = ECC_TABLES[level];
        const capBits = (Math.floor(rawDataModules(ver) / 8) - t.perBlock[ver] * t.blocks[ver]) * 8;
        put(0, Math.min(4, capBits - bits.length));
        put(0, (8 - (bits.length % 8)) % 8);
        const words: number[] = [];
        for (let i = 0; i < bits.length; i += 8) words.push(parseInt(bits.slice(i, i + 8).join(""), 2));
        for (let pad = 0xec; words.length * 8 < capBits; pad ^= 0xec ^ 0x11) words.push(pad);
        return new QrCode(ver, level, words);
      }
    }
    return null;
  }

  /** The text as UTF-8, as a code. */
  static encodeText(text: string, ecc: Ecc = "M"): QrCode | null {
    return QrCode.encode(new TextEncoder().encode(text), ecc);
  }

  private set(x: number, y: number, dark: boolean) {
    this.modules[y][x] = dark;
    this.isFunction[y][x] = true;
  }

  private drawFunctions() {
    const s = this.size;
    for (let i = 0; i < s; i++) {
      this.set(6, i, i % 2 === 0);
      this.set(i, 6, i % 2 === 0);
    }
    for (const [cx, cy] of [[3, 3], [s - 4, 3], [3, s - 4]]) {
      for (let dy = -4; dy <= 4; dy++) {
        for (let dx = -4; dx <= 4; dx++) {
          const x = cx + dx;
          const y = cy + dy;
          if (x < 0 || x >= s || y < 0 || y >= s) continue;
          const d = Math.max(Math.abs(dx), Math.abs(dy));
          this.set(x, y, d !== 2 && d !== 4);
        }
      }
    }
    const pos = this.alignmentPositions();
    const n = pos.length;
    for (let i = 0; i < n; i++) {
      for (let j = 0; j < n; j++) {
        if ((i === 0 && j === 0) || (i === 0 && j === n - 1) || (i === n - 1 && j === 0)) continue;
        for (let dy = -2; dy <= 2; dy++) {
          for (let dx = -2; dx <= 2; dx++) this.set(pos[i] + dx, pos[j] + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
        }
      }
    }
    this.drawFormat(0);
    this.drawVersion();
  }

  private alignmentPositions(): number[] {
    const v = this.version;
    if (v === 1) return [];
    const n = Math.floor(v / 7) + 2;
    const step = v === 32 ? 26 : Math.ceil((v * 4 + 4) / (n * 2 - 2)) * 2;
    const out = [6];
    for (let p = this.size - 7; out.length < n; p -= step) out.splice(1, 0, p);
    return out;
  }

  private drawFormat(mask: number) {
    const data = (ECC_TABLES[this.ecc].format << 3) | mask;
    let rem = data;
    for (let i = 0; i < 10; i++) rem = (rem << 1) ^ ((rem >>> 9) * 0x537);
    const bits = ((data << 10) | rem) ^ 0x5412;
    const s = this.size;
    for (let i = 0; i <= 5; i++) this.set(8, i, bit(bits, i));
    this.set(8, 7, bit(bits, 6));
    this.set(8, 8, bit(bits, 7));
    this.set(7, 8, bit(bits, 8));
    for (let i = 9; i < 15; i++) this.set(14 - i, 8, bit(bits, i));
    for (let i = 0; i < 8; i++) this.set(s - 1 - i, 8, bit(bits, i));
    for (let i = 8; i < 15; i++) this.set(8, s - 15 + i, bit(bits, i));
    this.set(8, s - 8, true);
  }

  private drawVersion() {
    if (this.version < 7) return;
    let rem = this.version;
    for (let i = 0; i < 12; i++) rem = (rem << 1) ^ ((rem >>> 11) * 0x1f25);
    const bits = (this.version << 12) | rem;
    for (let i = 0; i < 18; i++) {
      const a = this.size - 11 + (i % 3);
      const b = Math.floor(i / 3);
      this.set(a, b, bit(bits, i));
      this.set(b, a, bit(bits, i));
    }
  }

  private addEccAndInterleave(data: number[]): number[] {
    const { version: ver } = this;
    const t = ECC_TABLES[this.ecc];
    const numBlocks = t.blocks[ver];
    const eccLen = t.perBlock[ver];
    const raw = Math.floor(rawDataModules(ver) / 8);
    const numShort = numBlocks - (raw % numBlocks);
    const shortLen = Math.floor(raw / numBlocks);
    const blocks: number[][] = [];
    for (let i = 0, k = 0; i < numBlocks; i++) {
      const dat = data.slice(k, k + shortLen - eccLen + (i < numShort ? 0 : 1));
      k += dat.length;
      const ecc = reedSolomon(dat, eccLen);
      if (i < numShort) dat.push(0);
      blocks.push(dat.concat(ecc));
    }
    const out: number[] = [];
    for (let i = 0; i < blocks[0].length; i++) {
      blocks.forEach((b, j) => {
        if (i !== shortLen - eccLen || j >= numShort) out.push(b[i]);
      });
    }
    return out;
  }

  private drawCodewords(data: number[]) {
    const s = this.size;
    let i = 0;
    for (let right = s - 1; right >= 1; right -= 2) {
      if (right === 6) right = 5;
      for (let vert = 0; vert < s; vert++) {
        for (let j = 0; j < 2; j++) {
          const x = right - j;
          const upward = ((right + 1) & 2) === 0;
          const y = upward ? s - 1 - vert : vert;
          if (!this.isFunction[y][x] && i < data.length * 8) {
            this.modules[y][x] = bit(data[i >>> 3], 7 - (i & 7));
            i++;
          }
        }
      }
    }
  }

  private applyMask(mask: number) {
    for (let y = 0; y < this.size; y++) {
      for (let x = 0; x < this.size; x++) {
        let invert: boolean;
        switch (mask) {
          case 0: invert = (x + y) % 2 === 0; break;
          case 1: invert = y % 2 === 0; break;
          case 2: invert = x % 3 === 0; break;
          case 3: invert = (x + y) % 3 === 0; break;
          case 4: invert = (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0; break;
          case 5: invert = ((x * y) % 2) + ((x * y) % 3) === 0; break;
          case 6: invert = (((x * y) % 2) + ((x * y) % 3)) % 2 === 0; break;
          default: invert = (((x + y) % 2) + ((x * y) % 3)) % 2 === 0;
        }
        if (!this.isFunction[y][x] && invert) this.modules[y][x] = !this.modules[y][x];
      }
    }
  }

  /** The standard penalty score: runs, 2x2 blocks, finder-like patterns, dark/light balance. */
  private penalty(): number {
    const s = this.size;
    const m = this.modules;
    let score = 0;
    const lines: boolean[][] = [];
    for (let i = 0; i < s; i++) {
      lines.push(m[i]);
      lines.push(m.map((row) => row[i]));
    }
    for (const line of lines) {
      let run = 1;
      for (let i = 1; i <= s; i++) {
        if (i < s && line[i] === line[i - 1]) run++;
        else {
          if (run >= 5) score += 3 + (run - 5);
          run = 1;
        }
      }
      const str = line.map((d) => (d ? "1" : "0")).join("");
      for (const pat of ["10111010000", "00001011101"]) {
        for (let at = str.indexOf(pat); at >= 0; at = str.indexOf(pat, at + 1)) score += 40;
      }
    }
    for (let y = 0; y < s - 1; y++) {
      for (let x = 0; x < s - 1; x++) {
        if (m[y][x] === m[y][x + 1] && m[y][x] === m[y + 1][x] && m[y][x] === m[y + 1][x + 1]) score += 3;
      }
    }
    const dark = m.reduce((n, row) => n + row.filter(Boolean).length, 0);
    const total = s * s;
    score += (Math.ceil(Math.abs(dark * 20 - total * 10) / total) - 1) * 10;
    return score;
  }
}
