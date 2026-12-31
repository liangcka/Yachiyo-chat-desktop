export interface FuzzyMatch {
  score: number;
  /** 命中的字符下标，从小到大 */
  positions: number[];
}

const MATCH = 16;
const CONSECUTIVE = 10;
const SEPARATED = 9;
const CAMEL = 8;
const SEGMENT_START = 12;
/** 命中落在 emphasisFrom 之后（文件名）时每个字符的加分 */
const EMPHASIS = 3;
const NONE = -0x8000;

let scores = new Int16Array(0);
let origins = new Int16Array(0);

function boundaryBonus(text: string, index: number): number {
  if (index === 0) return SEGMENT_START;
  const previous = text.charCodeAt(index - 1);
  // / 与 \
  if (previous === 47 || previous === 92) return SEGMENT_START;
  // 空格 - . _ : ( [
  if (previous === 32 || previous === 45 || previous === 46 || previous === 95 || previous === 58 || previous === 40 || previous === 91) return SEPARATED;
  const current = text.charCodeAt(index);
  const upper = current >= 65 && current <= 90;
  return upper && !(previous >= 65 && previous <= 90) ? CAMEL : 0;
}

function isSubsequence(lower: string, query: string): boolean {
  let from = 0;
  for (const character of query) {
    const at = lower.indexOf(character, from);
    if (at < 0) return false;
    from = at + character.length;
  }
  return true;
}

/** 在所有对齐方式中取分数最高的一种：连续、位于单词开头的命中优先，间隔越大扣分越多 */
function alignToken(text: string, lower: string, query: string, emphasisFrom: number): FuzzyMatch | undefined {
  if (!isSubsequence(lower, query)) return undefined;
  const width = lower.length;
  const size = width * query.length;
  if (scores.length < size) {
    scores = new Int16Array(size * 2);
    origins = new Int16Array(size * 2);
  }
  for (let row = 0; row < query.length; row += 1) {
    /** 上一个字符命中在更早位置时的最好分数及其位置，随距离递减 */
    let gapScore = NONE;
    let gapOrigin = -1;
    for (let column = 0; column < width; column += 1) {
      const cell = row * width + column;
      scores[cell] = NONE;
      if (row > 0 && column > 1) {
        if (gapScore > NONE) gapScore -= 1;
        const candidate = scores[(row - 1) * width + column - 2] - 2;
        if (candidate > NONE && candidate > gapScore) {
          gapScore = candidate;
          gapOrigin = column - 2;
        }
      }
      if (lower[column] !== query[row]) continue;
      const own = MATCH + (column >= emphasisFrom ? EMPHASIS : 0);
      if (row === 0) {
        scores[cell] = own + boundaryBonus(text, column);
        origins[cell] = -1;
        continue;
      }
      const adjacent = column > 0 ? scores[(row - 1) * width + column - 1] : NONE;
      const joined = adjacent > NONE ? adjacent + CONSECUTIVE : NONE;
      const jumped = gapScore > NONE ? gapScore + boundaryBonus(text, column) : NONE;
      if (joined === NONE && jumped === NONE) continue;
      const best = Math.max(joined, jumped);
      scores[cell] = best + own;
      origins[cell] = joined >= jumped ? column - 1 : gapOrigin;
    }
  }
  const last = (query.length - 1) * width;
  let end = -1;
  for (let column = 0; column < width; column += 1) {
    if (scores[last + column] > NONE && (end < 0 || scores[last + column] > scores[last + end])) end = column;
  }
  if (end < 0) return undefined;
  const positions = new Array<number>(query.length);
  for (let row = query.length - 1, column = end; row >= 0; row -= 1) {
    positions[row] = column;
    column = origins[row * width + column];
  }
  return { score: scores[last + end], positions };
}

/**
 * 模糊匹配：查询按空格分成几段，每一段的字符都要按顺序出现。
 * lower 是预先转成小写的 text；emphasisFrom 之后的命中更重要，用于让文件名优先于目录
 */
export function fuzzyMatch(text: string, query: string, lower = text.toLowerCase(), emphasisFrom = 0): FuzzyMatch | undefined {
  // 个别字符转小写后长度会变，下标对不上时放弃高亮以外的匹配
  if (lower.length !== text.length) return undefined;
  let score = 0;
  const positions = new Set<number>();
  for (const token of query.toLowerCase().split(/\s+/u)) {
    if (token === "") continue;
    const match = alignToken(text, lower, token, emphasisFrom);
    if (match === undefined) return undefined;
    score += match.score;
    for (const position of match.positions) positions.add(position);
  }
  return { score, positions: [...positions].sort((a, b) => a - b) };
}
