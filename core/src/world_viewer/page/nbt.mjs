// Reads NBT, the format of Minecraft's chunks. The data comes from a world that anybody may
// have made: every length is checked before it is used.

/** Bytes of the payload of the tags with a fixed size (0 to 6). */
const FIXED_SIZE = [0, 1, 2, 4, 8, 4, 8];
const TAG = { BYTE_ARRAY: 7, STRING: 8, LIST: 9, COMPOUND: 10, INT_ARRAY: 11, LONG_ARRAY: 12 };
/** Cap on a decompressed chunk. Real ones take a few hundred KB. */
const MAX_INFLATED = 64 * 1024 * 1024;

const decoder = new TextDecoder();

/**
 * Root compound of `bytes`. `wanted(key, depth)` says which fields to keep; the others are
 * skipped without reading them.
 */
export function readNbt(bytes, wanted) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let at = 0;

  function advance(count) {
    if (count < 0 || at + count > bytes.length) throw new Error('damaged NBT');
    const start = at;
    at += count;
    return start;
  }

  const byte = () => bytes[advance(1)];
  const int = () => view.getInt32(advance(4));
  const skipString = () => advance(view.getUint16(advance(2)));

  function string() {
    const length = view.getUint16(advance(2));
    const start = advance(length);
    return decoder.decode(bytes.subarray(start, start + length));
  }

  function skip(tag) {
    if (tag < TAG.BYTE_ARRAY) {
      advance(FIXED_SIZE[tag]);
    } else if (tag === TAG.BYTE_ARRAY) {
      advance(int());
    } else if (tag === TAG.STRING) {
      skipString();
    } else if (tag === TAG.LIST) {
      skipList();
    } else if (tag === TAG.COMPOUND) {
      for (let entry = byte(); entry; entry = byte()) {
        skipString();
        skip(entry);
      }
    } else if (tag === TAG.INT_ARRAY) {
      advance(4 * int());
    } else if (tag === TAG.LONG_ARRAY) {
      advance(8 * int());
    } else {
      throw new Error('damaged NBT');
    }
  }

  function skipList() {
    const tag = byte();
    const length = Math.max(int(), 0);
    if (tag < TAG.BYTE_ARRAY) advance(FIXED_SIZE[tag] * length);
    else for (let i = 0; i < length; i++) skip(tag);
  }

  function list(depth) {
    const tag = byte();
    const length = int();
    if (tag === 0 && length > 0) throw new Error('damaged NBT');
    const out = [];
    for (let i = 0; i < length; i++) out.push(read(tag, depth + 1));
    return out;
  }

  function compound(depth) {
    const out = Object.create(null);
    for (let tag = byte(); tag; tag = byte()) {
      const key = string();
      if (wanted && !wanted(key, depth)) skip(tag);
      else out[key] = read(tag, depth + 1);
    }
    return out;
  }

  /** 32-bit words, in reading order. A long is two of them, high and low: BigInt is far slower. */
  function words(count, Type) {
    const start = advance(4 * count);
    const out = new Type(count);
    for (let i = 0; i < count; i++) out[i] = view.getInt32(start + 4 * i);
    return out;
  }

  function read(tag, depth) {
    switch (tag) {
      case 1: return view.getInt8(advance(1));
      case 2: return view.getInt16(advance(2));
      case 3: return int();
      case 4: return view.getBigInt64(advance(8));
      case 5: return view.getFloat32(advance(4));
      case 6: return view.getFloat64(advance(8));
      case TAG.BYTE_ARRAY: {
        const length = int();
        const start = advance(length);
        return bytes.subarray(start, start + length);
      }
      case TAG.STRING: return string();
      case TAG.LIST: return list(depth);
      case TAG.COMPOUND: return compound(depth);
      case TAG.INT_ARRAY: return words(int(), Int32Array);
      case TAG.LONG_ARRAY: return words(2 * int(), Uint32Array);
      default: throw new Error('damaged NBT');
    }
  }

  if (byte() !== TAG.COMPOUND) throw new Error('not NBT');
  skipString();
  return compound(0);
}

/** Decompresses a chunk. `kind` is the byte that the region file keeps next to it. */
export async function inflate(bytes, kind) {
  if (kind === 3) return bytes;
  const format = { 1: 'gzip', 2: 'deflate' }[kind];
  if (!format) throw new Error(`compression ${kind} is not supported`);
  const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream(format));
  const parts = [];
  let size = 0;
  for (const reader = stream.getReader(); ;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > MAX_INFLATED) {
      await reader.cancel();
      throw new Error('the chunk is too big');
    }
    parts.push(value);
  }
  const out = new Uint8Array(size);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}
