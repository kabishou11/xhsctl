// xhsctl websectiga 宿主环境：按 docs/spec/02e-websectiga-dsf.md §2.4 重写。
//
// 在 QuickJS 上下文中执行一次；随后在同一上下文运行服务端下发的 JSVMP 程序。
// 不依赖 Node 内建（base64 用纯 JS 实现，计时器为同步空实现——上游子进程也是
// 同步执行完就退出，定时器回调不会触发）。
(function (__global, __input) {
  'use strict';
  var UA = String(__input.userAgent || '');
  var PLATFORM = String(__input.platform || 'Win32');
  var PAGE_URL = String(__input.pageUrl || 'https://www.xiaohongshu.com/explore?channel_id=homefeed_recommend');

  // ---------- 函数伪装三件套：name + length + toString ----------
  var _origToString = Function.prototype.toString;
  var _nativeNames = new Set();
  var nativeToString = function toString() {
    if (_nativeNames.has(this)) {
      var name = this.name || '';
      return 'function ' + name + '() { [native code] }';
    }
    return _origToString.call(this);
  };
  Object.defineProperty(nativeToString, 'name', { value: 'toString', configurable: true });
  _nativeNames.add(nativeToString);

  function setFuncNative(fn, name, len) {
    if (!fn) return undefined;
    if (typeof name === 'number') { len = name; name = undefined; }
    if (typeof name === 'string') {
      Object.defineProperty(fn, 'name', { value: name, configurable: true });
    }
    if (typeof len === 'number') {
      Object.defineProperty(fn, 'length', { value: len, configurable: true });
    }
    _nativeNames.add(fn);
    Object.defineProperty(fn, 'toString', {
      enumerable: false, configurable: true, writable: true, value: nativeToString,
    });
    return fn;
  }
  // 全局接管 Function.prototype.toString
  Function.prototype.toString = nativeToString;

  // ---------- 对象伪装两件套：toString + Symbol.toStringTag ----------
  function setObjNative(obj, name) {
    Object.defineProperty(obj, 'toString', {
      enumerable: false, configurable: true, writable: true,
      value: function () { return '[object ' + name + ']'; },
    });
    Object.defineProperty(obj, Symbol.toStringTag, {
      configurable: true, enumerable: false, writable: false, value: name,
    });
    return obj;
  }

  // ---------- 原型链工厂 ----------
  function getNativeProto(ctorName, attrs) {
    attrs = attrs || {};
    var ctor = setFuncNative(function () { throw new TypeError('Illegal constructor'); }, ctorName, 0);
    var instance = Object.create(ctor.prototype);
    setObjNative(instance, ctorName);
    Object.assign(instance, attrs);
    return [ctor, instance];
  }

  // CLI 版：品牌经原型暴露，实例自有属性为空
  function nativeInstance(name) {
    var pair = getNativeProto(name, {});
    var Ctor = pair[0];
    var instance = pair[1];
    delete instance.toString;
    delete instance[Symbol.toStringTag];
    Object.defineProperty(Ctor.prototype, Symbol.toStringTag, { value: name, configurable: true });
    return [Ctor, instance];
  }

  function defineReadonly(proto, values) {
    Object.keys(values).forEach(function (key) {
      var value = values[key];
      Object.defineProperty(proto, key, {
        get: setFuncNative(function get() { return value; }, 'get ' + key, 0),
        enumerable: true,
        configurable: true,
      });
    });
  }

  // ---------- base64（纯 JS，替代 Node Buffer） ----------
  var B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  function atobImpl(value) {
    var s = String(value).replace(/[^A-Za-z0-9+/=]/g, '');
    var out = '';
    var acc = 0;
    var bits = 0;
    for (var i = 0; i < s.length; i += 1) {
      var c = s.charAt(i);
      if (c === '=') break;
      var idx = B64.indexOf(c);
      if (idx < 0) continue;
      acc = (acc << 6) | idx;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        out += String.fromCharCode((acc >> bits) & 0xff);
      }
    }
    return out;
  }
  function btoaImpl(value) {
    var s = String(value);
    var out = '';
    for (var i = 0; i < s.length; i += 3) {
      var b0 = s.charCodeAt(i) & 0xff;
      var has1 = i + 1 < s.length;
      var has2 = i + 2 < s.length;
      var b1 = has1 ? s.charCodeAt(i + 1) & 0xff : 0;
      var b2 = has2 ? s.charCodeAt(i + 2) & 0xff : 0;
      out += B64.charAt(b0 >> 2);
      out += B64.charAt(((b0 & 3) << 4) | (b1 >> 4));
      out += has1 ? B64.charAt(((b1 & 15) << 2) | (b2 >> 6)) : '=';
      out += has2 ? B64.charAt(b2 & 63) : '=';
    }
    return out;
  }

  // ---------- URL 解析（Location 用） ----------
  function parseUrl(href) {
    var m = /^([A-Za-z][A-Za-z0-9+.-]*:)\/\/([^\/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/.exec(href) || [];
    var protocol = m[1] || 'https:';
    var host = m[2] || '';
    var pathname = m[3] || '/';
    var search = m[4] || '';
    var hash = m[5] || '';
    var hostname = host;
    var port = '';
    var colon = host.lastIndexOf(':');
    if (colon > -1 && host.indexOf(']') < colon) {
      hostname = host.slice(0, colon);
      port = host.slice(colon + 1);
    }
    return {
      href: href, protocol: protocol, host: host, hostname: hostname, port: port,
      pathname: pathname, search: search, hash: hash, origin: protocol + '//' + host,
    };
  }

  // ---------- Window ----------
  var windowPair = nativeInstance('Window');
  var Window = windowPair[0];
  var fakeWindow = windowPair[1];

  // ---------- Navigator ----------
  var navPair = nativeInstance('Navigator');
  var Navigator = navPair[0];
  var fakeNavigator = navPair[1];
  defineReadonly(Navigator.prototype, {
    appCodeName: 'Mozilla',
    appName: 'Netscape',
    appVersion: UA.slice(8),
    cookieEnabled: true,
    hardwareConcurrency: 8,
    language: 'zh-CN',
    languages: Object.freeze(['zh-CN', 'zh', 'en']),
    maxTouchPoints: 0,
    platform: PLATFORM,
    product: 'Gecko',
    productSub: '20030107',
    userAgent: UA,
    vendor: 'Google Inc.',
    webdriver: false,
  });

  // ---------- Location ----------
  var locPair = nativeInstance('Location');
  var Location = locPair[0];
  var fakeLocation = locPair[1];
  var parsedUrl = parseUrl(PAGE_URL);
  defineReadonly(Location.prototype, {
    href: PAGE_URL,
    protocol: parsedUrl.protocol,
    host: parsedUrl.host,
    hostname: parsedUrl.hostname,
    port: parsedUrl.port,
    pathname: parsedUrl.pathname,
    search: parsedUrl.search,
    hash: parsedUrl.hash,
    origin: parsedUrl.origin,
  });
  Location.prototype.toString = setFuncNative(function toString() { return PAGE_URL; }, 'toString', 0);

  // ---------- DOM ----------
  var divPair = nativeInstance('HTMLDivElement');
  var HTMLDivElement = divPair[0];
  HTMLDivElement.prototype.getAttribute = setFuncNative(function getAttribute() { return null; }, 'getAttribute', 1);
  HTMLDivElement.prototype.setAttribute = setFuncNative(function setAttribute() {}, 'setAttribute', 2);
  HTMLDivElement.prototype.appendChild = setFuncNative(function appendChild() {
    throw new TypeError('Illegal invocation');
  }, 'appendChild', 1);
  Object.defineProperty(HTMLDivElement.prototype, 'style', {
    get: setFuncNative(function get() { return {}; }, 'get style', 0),
    configurable: true,
  });

  var htmlPair = nativeInstance('HTMLHtmlElement');
  var HTMLHtmlElement = htmlPair[0];
  var fakeDocumentElement = htmlPair[1];
  HTMLHtmlElement.prototype.getAttribute = setFuncNative(function getAttribute() { return null; }, 'getAttribute', 1);

  var bodyPair = nativeInstance('HTMLBodyElement');
  var HTMLBodyElement = bodyPair[0];
  var fakeBody = bodyPair[1];
  HTMLBodyElement.prototype.appendChild = setFuncNative(function appendChild(child) { return child; }, 'appendChild', 1);

  var docPair = nativeInstance('HTMLDocument');
  var HTMLDocument = docPair[0];
  var fakeDocument = docPair[1];
  HTMLDocument.prototype.createElement = setFuncNative(function createElement() {
    return Object.create(HTMLDivElement.prototype);
  }, 'createElement', 1);
  HTMLDocument.prototype.addEventListener = setFuncNative(function addEventListener() {}, 'addEventListener', 2);
  HTMLDocument.prototype.removeEventListener = setFuncNative(function removeEventListener() {}, 'removeEventListener', 2);
  defineReadonly(HTMLDocument.prototype, {
    body: fakeBody,
    documentElement: fakeDocumentElement,
    domain: 'xiaohongshu.com',
    hidden: false,
    referrer: '',
    title: '',
    URL: PAGE_URL,
    visibilityState: 'visible',
  });

  var extPair = nativeInstance('External');
  var External = extPair[0];
  var fakeExternal = extPair[1];
  External.prototype.toString = setFuncNative(function toString() { return '[object External]'; }, 'toString', 0);

  var imgPair = nativeInstance('HTMLImageElement');
  var HTMLImageElement = imgPair[0];
  ['alt', 'src', 'srcset', 'sizes', 'crossOrigin', 'useMap', 'isMap', 'width', 'height',
   'naturalWidth', 'naturalHeight', 'complete', 'currentSrc', 'referrerPolicy'].forEach(function (key) {
    Object.defineProperty(HTMLImageElement.prototype, key, {
      get: setFuncNative(function get() { return ''; }, 'get ' + key, 0),
      set: setFuncNative(function set() {}, 'set ' + key, 1),
      configurable: true,
      enumerable: true,
    });
  });
  var Image = setFuncNative(function Image() {
    return Object.create(HTMLImageElement.prototype);
  }, 'Image', 0);
  Image.prototype = HTMLImageElement.prototype;

  // ---------- Screen / History ----------
  var screenPair = nativeInstance('Screen');
  var Screen = screenPair[0];
  var fakeScreen = screenPair[1];
  defineReadonly(Screen.prototype, {
    width: 1920, height: 1080, availWidth: 1920, availHeight: 1040, colorDepth: 24, pixelDepth: 24,
  });

  var historyPair = nativeInstance('History');
  var History = historyPair[0];
  var fakeHistory = historyPair[1];
  defineReadonly(History.prototype, { length: 1, state: null });

  // ---------- atob / btoa / 计时器 -------------
  var nativeAtob = setFuncNative(function atob(value) { return atobImpl(value); }, 'atob', 1);
  var nativeBtoa = setFuncNative(function btoa(value) { return btoaImpl(value); }, 'btoa', 1);
  var timerId = 0;
  function fakeSetTimeout() { timerId += 1; return timerId; }
  function fakeClearTimeout() {}
  var nativeSetTimeout = setFuncNative(fakeSetTimeout, 'setTimeout', 1);
  var nativeClearTimeout = setFuncNative(fakeClearTimeout, 'clearTimeout', 1);

  // ---------- console 兜底（QuickJS 无 Node 的 console） ----------
  if (typeof __global.console === 'undefined') {
    var __noop = function () {};
    __global.console = { log: __noop, info: __noop, warn: __noop, error: __noop, debug: __noop };
  }

  // ---------- Window 成员 ----------
  Object.assign(fakeWindow, {
    Array: Array, Boolean: Boolean, Date: Date, Function: Function, Image: Image,
    JSON: JSON, Location: Location, Math: Math, Navigator: Navigator, Number: Number,
    Object: Object, RegExp: RegExp, String: String, Window: Window,
    atob: nativeAtob, btoa: nativeBtoa, console: __global.console,
    document: fakeDocument, escape: __global.escape, external: fakeExternal,
    history: fakeHistory, location: fakeLocation, navigator: fakeNavigator, screen: fakeScreen,
    encodeURIComponent: __global.encodeURIComponent,
    setTimeout: nativeSetTimeout, clearTimeout: nativeClearTimeout,
  });
  fakeWindow.window = fakeWindow;
  fakeWindow.self = fakeWindow;
  fakeWindow.top = fakeWindow;
  fakeWindow.parent = fakeWindow;
  fakeWindow.frames = [fakeWindow];

  // ---------- seccallback（结果写回真实全局） ----------
  __global.__xhsctl_result = '';
  fakeWindow.seccallback = setFuncNative(function seccallback(value) {
    __global.__xhsctl_result = String(value || '');
  }, 'seccallback', 1);

  // ---------- 挂载全局引用（替换全局对象上的属性；真实全局对象本身不变） ----------
  var globals = {
    window: fakeWindow, self: fakeWindow, top: fakeWindow, parent: fakeWindow,
    globalThis: fakeWindow, document: fakeDocument, navigator: fakeNavigator, location: fakeLocation,
  };
  Object.keys(globals).forEach(function (key) {
    Object.defineProperty(__global, key, {
      value: globals[key], writable: true, configurable: true, enumerable: true,
    });
  });

  // 浏览器 window 既是全局对象，裸标识符（setTimeout/atob/btoa/clearTimeout）也能解析；
  // Node 本身也有这些全局，这里补到真实全局对象上保持等价。
  var extraGlobals = {
    atob: nativeAtob, btoa: nativeBtoa,
    setTimeout: nativeSetTimeout, clearTimeout: nativeClearTimeout,
  };
  Object.keys(extraGlobals).forEach(function (key) {
    Object.defineProperty(__global, key, {
      value: extraGlobals[key], writable: true, configurable: true, enumerable: true,
    });
  });
})(globalThis, __xhsctl_input);
