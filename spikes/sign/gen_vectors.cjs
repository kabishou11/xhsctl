/**
 * M0 验证 3：签名已知答案测试的参考向量生成器。
 *
 * 作用：加载上游 Spider_XHS 的四个纯算法 JS（sign.js / mns.js / xs_common.js / b1.js，
 * 均只依赖 Node 内置模块），在“时间与随机量全部注入”的前提下产出确定性向量，
 * 供 Rust 移植做逐字节比对。
 *
 * 这是测试工具，不属于产品代码。上游文件只被按路径加载，不被复制。
 *
 * 用法：node gen_vectors.cjs <上游 xhs_core/js 目录> <上游 xhs_pc/js 目录> <输出文件>
 */
'use strict';

const fs = require('fs');
const path = require('path');

const [, , coreJsDir, pcJsDir, outFile] = process.argv;
if (!coreJsDir || !pcJsDir || !outFile) {
  console.error('用法: node gen_vectors.cjs <core js 目录> <pc js 目录> <输出文件>');
  process.exit(2);
}

const signMod = require(path.join(coreJsDir, 'sign.js'));
const mns = require(path.join(coreJsDir, 'mns.js'));
const xsCommonMod = require(path.join(coreJsDir, 'xs_common.js'));
const b1mod = require(path.join(coreJsDir, 'b1.js'));
const reference = JSON.parse(fs.readFileSync(path.join(pcJsDir, 'reference_profile.json'), 'utf8'));

const release = reference.release;
const stages = reference.mnsStages;

// 固定输入：全部来自参考档案或人为定值，保证可复现
const A1 = '1910f2a3000000000000000000000000000000000000000000000000000000'; // 52 位（下面对齐长度）
const A1_52 = A1.slice(0, 52);
const LOADTS = 1760000000000;
const WEB_BUILD = release.webBuild; // 6.57.6
const SIGN_VERSION = release.signVersion; // 4.4.3
const NOW = 1760000001234;
const XT = '1760000001235';
const DSL_PAIR = `${NOW};1234567890abcdef1234567890abcdef`;

function stage(name) {
  const s = stages[name];
  return { tier: s.tier, envConst: s.envConst, envFpTailHex: s.envFpTailHex };
}

function hexToBytes(hex) {
  const out = [];
  for (let i = 0; i < hex.length; i += 2) out.push(parseInt(hex.slice(i, i + 2), 16));
  return out;
}

// 确定性伪随机（xorshift32），仅用于生成测试字节
function prng(seed) {
  let x = seed >>> 0;
  return () => {
    x ^= x << 13; x >>>= 0;
    x ^= x >>> 17;
    x ^= x << 5; x >>>= 0;
    return x;
  };
}

const vectors = {
  generator: 'xhsctl M0 参考向量（上游 Spider_XHS core JS）',
  inputs: { a1: A1_52, loadts: LOADTS, webBuild: WEB_BUILD, signVersion: SIGN_VERSION, now: NOW },
  gens9: [],
  xs_common: [],
  b1: [],
  b1_encode: [],
  base64_custom: [],
  base58_custom: [],
  dsf: [],
  mns_pack: [],
  mns_sign: [],
  sign_full: [],
  web_ssk: [],
};

// ---------- gens9 ----------
for (const text of ['', 'null', 'abc', 'xhswebmplfbt', 'ZmserbBoHQtNP+wOcza/LpngG8yJq42KWYj0DSfdikx3VT16IlUAFM97hECvuRX5']) {
  vectors.gens9.push({ input: text, output: xsCommonMod.gens9(text) });
}

// ---------- b1：先产出一个确定性的 b1，后面 xs_common / signFull 复用 ----------
const B1_OPTIONS = { now: NOW, timeOrigin: NOW - 2151.1 };
const b1Generated = b1mod.generateB1(B1_OPTIONS);
const REAL_B1 = b1Generated.b1;
vectors.b1.push({ label: '默认冷启动档案', input: B1_OPTIONS, output: b1Generated });

// 遥测参数必须放在 telemetry 里才会生效；这里覆盖活跃/非活跃两种档案的各种分支
const B1_CASES = [
  ['活跃档案 + 覆盖遥测', {
    now: NOW,
    telemetry: {
      profile: 'active', timeOrigin: NOW - 98765.432, firstInteraction: 1234.5,
      mouse: { me: 80, md: 7 }, page: { sc: 12 }, state: { kr: 3 },
      keyboard: { kd: 4, ku: 4 }, features: { ae: 1.5, bf: null },
    },
  }],
  ['旧名活跃档案 + 新增键 + bf 成对覆盖', {
    now: NOW,
    telemetry: {
      profile: 'legacy-active', sessionAgeMs: 98765.432,
      mouse: { me: 1.25, zz: 0 },
      features: { bf: { ar: 0.5, fr: 2 }, fi: 0.0001 },
    },
  }],
  ['非活跃档案 + 全部计数覆盖', {
    now: NOW,
    telemetry: {
      mouse: { me: 3 }, page: { ulr: 9, extra: 1 }, state: { h: 1 }, keyboard: { k: 2 }, features: { ak: 2.5 },
    },
  }],
  ['显式环境字段 + 超长 x82 截断到 300', {
    now: NOW,
    sdkVersion: '4.4.3', x39: 18, frameCount: 3, canvasFingerprint: 'canvas#hash',
    x82: '1|' + Array.from({ length: 80 }, (_, i) => `__k${i}__`).join('|'),
    x50: '131,88,104', overrides: { x46: 'true' },
  }],
  ['直接给出 x84 与 windowKeys', {
    now: NOW, x84: 'custom-x84', windowKeys: ['a', 'b', 'c'], webdriver: true, x48: 'u48',
  }],
];
for (const [label, options] of B1_CASES) {
  vectors.b1.push({ label, input: options, output: b1mod.generateB1(options) });
}

// 固定的 mini 字段（乱序 + 缺键），只测 RC4 + Base64 的编码
const MINI_FIXED = {
  x84: 'A', x33: '0', x50: '131,88,103', x36: '2', x37: '0|0|0',
};
vectors.b1_encode.push({ input: MINI_FIXED, output: b1mod.encodeB1FromMini(MINI_FIXED) });
vectors.b1_encode.push({ input: { x33: '0' }, output: b1mod.encodeB1FromMini({ x33: '0' }) });

// ---------- 自定义 Base64 / Base58 ----------
const rnd = prng(0x5eed1234);
for (const len of [0, 1, 2, 3, 4, 5, 6, 16, 144, 148]) {
  const bytes = Array.from({ length: len }, () => rnd() & 255);
  vectors.base64_custom.push({ input: bytes, output: mns.base64Custom(bytes) });
  vectors.base58_custom.push({ input: bytes, output: mns.base58Custom(bytes) });
}
vectors.base58_custom.push({ input: [0, 0, 0, 1], output: mns.base58Custom([0, 0, 0, 1]) });
vectors.base58_custom.push({ input: [0], output: mns.base58Custom([0]) });

// ---------- dsf（静态 ARX 哈希） ----------
for (const len of [0, 1, 7, 8, 9, 24, 64, 100]) {
  const bytes = Array.from({ length: len }, () => rnd() & 255);
  vectors.dsf.push({ input: bytes, output: mns.dsf(bytes) });
}
{
  const bytes = Array.from({ length: 24 }, (_, i) => (i * 37 + 11) & 255);
  vectors.dsf.push({ input: bytes, output: mns.dsf(bytes) });
}

// ---------- MNS pack 与三档签名 ----------
const APIS = [
  '/api/sns/web/v1/user/posted?num=30&cursor=&user_id=5ff0e6a1000000000101',
  '/api/sns/web/v2/search/notes',
  '/api/sec/v1/scripting',
];
const DATAS = ['', '{"keyword":"穿搭","page":1}', '{"keyword":"咖啡","page":2,"page_size":20,"sort":"general"}'];

function packInput(overrides) {
  const st = overrides.stage;
  return {
    api: overrides.api,
    data: overrides.data,
    a1: A1_52,
    appId: overrides.appId || release.appId,
    deviceTag: overrides.deviceTag || 'a3',
    version: overrides.version >>> 0,
    ts: overrides.ts,
    loadts: LOADTS,
    seq: overrides.seq,
    envConst: st.envConst,
    envFpTail: hexToBytes(st.envFpTailHex),
    fullLen: undefined,
    ...overrides.extra,
  };
}

let caseNo = 0;
for (const [stageName, st] of Object.entries(stages)) {
  for (let i = 0; i < 4; i += 1) {
    const api = APIS[i % APIS.length];
    const data = DATAS[(i + 1) % DATAS.length];
    const overrides = {
      stage: st,
      api,
      data,
      version: (0x9e3779b9 * (caseNo + 1)) >>> 0,
      ts: NOW + i * 1000,
      seq: 100 + caseNo,
    };
    const p = packInput(overrides);
    const plain = mns.packPlaintext(p);
    vectors.mns_pack.push({ label: `${stageName} #${i}`, input: p, output: plain, length: plain.length });
    vectors.mns_sign.push({ label: `${stageName} #${i}`, input: p, tier: st.tier, output: mns.signTier(p, st.tier) });
    caseNo += 1;
  }
}
// deviceTag = nop（DS 未就绪）与显式 dsSigBytes
{
  const st = { tier: '0101', envConst: 1327, envFpTailHex: 'f9536767c9b581635e0744fa8415' };
  const p = packInput({ stage: st, api: APIS[0], data: '', version: 305419896, ts: NOW, seq: 1, deviceTag: 'nop' });
  const plain = mns.packPlaintext(p);
  vectors.mns_pack.push({ label: 'nop', input: p, output: plain, length: plain.length });
  vectors.mns_sign.push({ label: 'nop', input: p, tier: '0101', output: mns.signTier(p, '0101') });
}
{
  const st = { tier: '0301', envConst: 1352, envFpTailHex: 'f9416767c9b581635e0744fa8415' };
  const dsSigBytes = Array.from({ length: 16 }, () => rnd() & 255);
  const p = packInput({
    stage: st, api: APIS[1], data: DATAS[2], version: 0xdeadbeef, ts: NOW + 7777, seq: 42,
    extra: { dsSigBytes },
  });
  const plain = mns.packPlaintext(p);
  vectors.mns_pack.push({ label: '显式 dsSigBytes', input: p, output: plain, length: plain.length });
  vectors.mns_sign.push({ label: '显式 dsSigBytes', input: p, tier: '0301', output: mns.signTier(p, '0301') });
}

// ---------- webSsk ----------
{
  const secret = Buffer.from(Array.from({ length: 33 }, (_, i) => (i * 7 + 3) & 255));
  const webSsk = JSON.stringify({ 'xhs-pc-web': secret.toString('base64') });
  const md5Full = Array.from({ length: 16 }, (_, i) => (i * 11 + 5) & 255);
  vectors.web_ssk.push({
    label: '固定 nonce 与时间戳',
    input: { md5FullBytes: md5Full, webSsk, appId: 'xhs-pc-web', sskRandom: 0x0d0c0b0a, sskTimestamp: 1760000001234 },
    output: signMod.buildEncSskSign(md5Full, webSsk, 'xhs-pc-web', { sskRandom: 0x0d0c0b0a, sskTimestamp: 1760000001234 }),
  });
}

// ---------- xs_common ----------
function xsCommonCase(label, b1, options) {
  vectors.xs_common.push({
    label,
    input: { a1: A1_52, xt: XT, xs: 'XYS_placeholder', dslPair: DSL_PAIR, b1, options },
    output: xsCommonMod.xsCommon(A1_52, XT, 'XYS_placeholder', DSL_PAIR, b1, options),
  });
}
xsCommonCase('冷链 b1 为空串', '', {});
xsCommonCase('稳态 b1', REAL_B1, { signCount: 7, webBuild: WEB_BUILD, signVersion: SIGN_VERSION, platform: release.platform, appId: release.appId });
xsCommonCase('b1b1 非 1 且 signCount 为 0', REAL_B1, { b1b1: '2', signCount: 0, webBuild: WEB_BUILD });
xsCommonCase('webBuild 以字符串传入', REAL_B1, '6.47.2');
xsCommonCase('Creator 应用标识', REAL_B1, { signCount: 3, webBuild: '1.26.0', signVersion: '4.3.6', platform: 'Windows', appId: 'ugc' });

// ---------- signFull ----------
const COOKIE = `a1=${A1_52}; webBuild=${WEB_BUILD}; loadts=${LOADTS}`;
const webSskCase = vectors.web_ssk[0].input.webSsk;

function fullCase(label, overrides) {
  const st = overrides.stage;
  const input = {
    api: overrides.api,
    data: overrides.data,
    cookie: COOKIE,
    now: overrides.now ?? NOW,
    version: overrides.version >>> 0,
    loadts: LOADTS,
    seq: overrides.seq,
    envConst: st.envConst,
    envFpTail: hexToBytes(st.envFpTailHex),
    tier: st.tier,
    deviceTag: overrides.deviceTag || 'a3',
    xt: XT,
    b1: overrides.b1,
    dslPair: overrides.dslPair,
    webBuild: WEB_BUILD,
    signVersion: SIGN_VERSION,
    appId: overrides.appId || release.appId,
    platform: release.platform,
    signCount: overrides.signCount ?? 0,
  };
  if (overrides.webSsk) {
    input.webSsk = webSskCase;
    input.sskRandom = 0x0d0c0b0a;
    input.sskTimestamp = NOW;
  }
  if (overrides.signCount !== undefined && overrides.dslPair) input.signCount = overrides.signCount;
  vectors.sign_full.push({ label, input, output: signMod.signFull(input) });
}

fullCase('冷链 security 0201，b1 为空', {
  stage: stage('security'), api: '/api/sec/v1/scripting', data: '{"callFrom":"web","callback":"","type":"ds","appId":"xhs-pc-web"}',
  version: 1, seq: 1, b1: '', dslPair: `;${NOW}`, deviceTag: 'nop',
});
fullCase('冷链 coldContent 0101', {
  stage: stage('coldContent'), api: APIS[0], data: '', version: 2, seq: 5, b1: '', dslPair: `;${NOW}`, deviceTag: 'nop',
});
fullCase('稳态 0301 GET', {
  stage: stage('steadyContent'), api: APIS[0], data: '', version: 3, seq: 120, b1: REAL_B1, dslPair: DSL_PAIR, signCount: 44,
});
fullCase('稳态 0301 POST 对象 body', {
  stage: stage('steadyContent'), api: APIS[1], data: { keyword: '穿搭', page: 1, page_size: 20 }, version: 4, seq: 121,
  b1: REAL_B1, dslPair: DSL_PAIR, signCount: 45,
});
fullCase('稳态 0301 POST 字符串 body（非 ASCII）', {
  stage: stage('steadyContent'), api: APIS[1], data: '{"keyword":"咖啡 探店","page":2}', version: 5, seq: 122,
  b1: REAL_B1, dslPair: DSL_PAIR, signCount: 46,
});
fullCase('稳态 0301 带 webSsk', {
  stage: stage('steadyContent'), api: APIS[2], data: '{"callFrom":"web","callback":"seccallback"}', version: 6, seq: 123,
  b1: REAL_B1, dslPair: DSL_PAIR, signCount: 47, webSsk: true,
});
fullCase('稳态 0301 无 dslPair（不产出 xs_common）', {
  stage: stage('steadyContent'), api: APIS[0], data: '', version: 7, seq: 124, b1: '', dslPair: '',
});
fullCase('Creator ugc 0101', {
  stage: { tier: '0101', envConst: 1332, envFpTailHex: 'f9526767c9b581635e0744fa8415' }, api: '/web_api/sns/v1/search/topic',
  data: '{"keyword":"咖啡","suggest_topic_request":{"title":"咖啡"},"page":{"page_size":10,"page":1}}',
  version: 8, seq: 9, b1: REAL_B1, dslPair: DSL_PAIR, appId: 'ugc', deviceTag: 'a1', signCount: 9,
});
fullCase('now 未注入时取 Date.now（仅校验结构，不比对字节）', {
  stage: stage('steadyContent'), api: APIS[0], data: '', version: 9, seq: 125, b1: REAL_B1, dslPair: DSL_PAIR, signCount: 48,
  now: undefined,
});

fs.mkdirSync(path.dirname(outFile), { recursive: true });
fs.writeFileSync(outFile, JSON.stringify(vectors, null, 1) + '\n', 'utf8');
const total = Object.values(vectors).reduce((n, v) => n + (Array.isArray(v) ? v.length : 0), 0);
console.log(`已写出 ${total} 条向量 → ${outFile}`);
console.log(`  gens9=${vectors.gens9.length} xs_common=${vectors.xs_common.length} b1=${vectors.b1.length} ` +
  `b1_encode=${vectors.b1_encode.length} base64=${vectors.base64_custom.length} base58=${vectors.base58_custom.length} ` +
  `dsf=${vectors.dsf.length} pack=${vectors.mns_pack.length} sign=${vectors.mns_sign.length} full=${vectors.sign_full.length}`);
console.log(`  b1 长度=${REAL_B1.length}`);
