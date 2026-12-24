//! JS 运行时：在 QuickJS（rquickjs）里执行服务端下发的 `websectiga` 程序。
//!
//! 对应 `docs/spec/02e-websectiga-dsf.md` §2 与 `docs/spec/11-js-runtime.md`
//! §3.7 / §3.11：宿主环境 `harness.js` 按规格 §2.4 重写（伪装 window /
//! document / navigator / location 等，`Function.prototype.toString` 报告
//! `[native code]`）；程序调用 `window.seccallback(value)` 时记录结果（最后一次
//! 调用生效）；超时通过中断处理器打断死循环。
//!
//! 与上游 Node 子进程的差异（均为有意）：
//! - 计时器 `setTimeout` 为同步空实现（上游子进程同步执行完就退出，回调不会触发）；
//! - 不提供 `process` / `Buffer`（原生就不存在，无需显式隐藏）；
//! - `atob` / `btoa` 为纯 JS 实现。

use std::time::{Duration, Instant};

use rquickjs::{Context, Exception, Runtime};

use crate::api::{PcLoginError, WebsectigaRuntime};

/// 宿主环境脚本（按规格 §2.4 重写，不依赖 Node 内建）。
const HARNESS_JS: &str = include_str!("harness.js");

/// 默认执行超时（PC 路径 `timeoutMs = 15000`）。
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

/// VM 执行错误。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VmError {
    /// 程序文本过短（`< 1000` 字符）。
    #[error("scripting code is empty or truncated")]
    CodeTooShort,
    /// 程序文本缺少 JSVMP 标记（`\w+\(\)\(window,\{`）。
    #[error("invalid scripting JSVMP code")]
    InvalidCode,
    /// 执行期错误（JS 异常或运行时错误）。
    #[error("websectiga runtime failed: {0}")]
    Runtime(String),
    /// 结果不是 64 位十六进制。
    #[error("websectiga runtime output invalid: {0}")]
    InvalidOutput(String),
    /// 执行超时（中断处理器打断）。
    #[error("websectiga program timed out after {0:?}")]
    Timeout(Duration),
}

/// `\w+\(\)\(window,\{` 的朴素扫描（`\w` = 字母/数字/下划线）。
fn has_jsvmp_marker(code: &str) -> bool {
    const NEEDLE: &str = "()(window,{";
    let bytes = code.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut from = 0;
    while let Some(relative) = code[from..].find(NEEDLE) {
        let index = from + relative;
        if index > 0 && is_word(bytes[index - 1]) {
            return true;
        }
        from = index + 1;
    }
    false
}

/// 64 位十六进制（大小写都接受）。
fn is_hex64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// 把当前 JS 异常转成可读消息。
fn describe_exception(ctx: &rquickjs::Ctx<'_>) -> String {
    let value = ctx.catch();
    if let Some(object) = value.as_object()
        && let Some(exception) = Exception::from_object(object.clone())
        && let Some(message) = exception.message()
    {
        return message;
    }
    "JS exception".to_owned()
}

/// `websectiga` 程序的执行器（内嵌 QuickJS，每次调用新建运行时）。
#[derive(Debug, Clone)]
pub struct WebsectigaVm {
    timeout: Duration,
}

impl Default for WebsectigaVm {
    fn default() -> Self {
        Self::new()
    }
}

impl WebsectigaVm {
    /// 默认超时（15 秒）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// 自定义超时。
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 运行一段 `websectiga` 程序，返回 64 位十六进制结果（**原样返回，不转小写**）。
    ///
    /// `platform` 在本模块只透传（PC 路径固定 `Win32`）。
    ///
    /// # Errors
    /// 程序过短 / 无标记 / JS 异常 / 超时 / 输出非 64 hex，见 [`VmError`]。
    pub fn run(
        &self,
        code: &str,
        user_agent: &str,
        platform: &str,
        page_url: &str,
    ) -> Result<String, VmError> {
        if code.len() < 1000 {
            return Err(VmError::CodeTooShort);
        }
        if !has_jsvmp_marker(code) {
            return Err(VmError::InvalidCode);
        }
        let input = serde_json::json!({
            "userAgent": user_agent,
            "platform": platform,
            "pageUrl": page_url,
        });
        let prelude = format!("var __xhsctl_input = {input};");
        let deadline = Instant::now() + self.timeout;
        let timeout = self.timeout;

        let runtime = Runtime::new().map_err(|err| VmError::Runtime(err.to_string()))?;
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
        let context = Context::full(&runtime).map_err(|err| VmError::Runtime(err.to_string()))?;

        let outcome: Result<String, VmError> = context.with(|ctx| {
            let eval = |source: String| -> Result<(), VmError> {
                if let Err(err) = ctx.eval::<(), _>(source) {
                    if Instant::now() >= deadline {
                        return Err(VmError::Timeout(timeout));
                    }
                    let detail = describe_exception(&ctx);
                    return Err(VmError::Runtime(format!("{err}: {detail}")));
                }
                Ok(())
            };
            eval(prelude)?;
            eval(HARNESS_JS.to_owned())?;
            eval(code.to_owned())?;
            let result: String = ctx
                .globals()
                .get("__xhsctl_result")
                .map_err(|err| VmError::Runtime(err.to_string()))?;
            Ok(result)
        });
        runtime.set_interrupt_handler(None);

        let result = outcome?;
        if !is_hex64(&result) {
            return Err(VmError::InvalidOutput(result));
        }
        Ok(result)
    }
}

impl WebsectigaRuntime for WebsectigaVm {
    fn generate(
        &self,
        code: &str,
        user_agent: &str,
        page_url: &str,
    ) -> Result<String, PcLoginError> {
        self.run(code, user_agent, "Win32", page_url)
            .map_err(|err| PcLoginError::Websectiga(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一段满足「≥1000 字符 + JSVMP 标记」的程序：
    /// 填充注释补足长度，再执行给定的 JS 语句体（可以访问 window/document 等）。
    fn program(body: &str) -> String {
        let mut source =
            String::from("/* xhsctl test program */\nvar __marker = \"fake()(window,{}\";\n");
        source.push_str(body);
        source.push('\n');
        while source.len() < 1200 {
            source.push_str("// padding padding padding padding padding padding padding padding\n");
        }
        source
    }

    const TOKEN: &str = "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0a1b2";

    #[test]
    fn runs_program_that_calls_seccallback() {
        let code = program(&format!("window.seccallback('{TOKEN}');"));
        let vm = WebsectigaVm::new();
        let result = vm
            .run(
                &code,
                "Mozilla/5.0 Chrome/155.0.0.0",
                "Win32",
                "https://www.xiaohongshu.com/explore",
            )
            .expect("执行成功");
        assert_eq!(result, TOKEN);
    }

    #[test]
    fn exposes_disguised_browser_globals() {
        // 程序自查宿主对象：全部通过才返回 TOKEN，否则返回 'bad'
        let body = format!(
            r"
(function () {{
  var ok = true;
  ok = ok && typeof window === 'object' && window.window === window;
  ok = ok && window.self === window && window.top === window && window.parent === window;
  ok = ok && window.frames[0] === window;
  ok = ok && globalThis === window;
  ok = ok && navigator.userAgent.indexOf('Chrome/155') > -1;
  ok = ok && navigator.platform === 'Win32';
  ok = ok && navigator.languages.length === 3;
  ok = ok && location.href === 'https://www.xiaohongshu.com/explore';
  ok = ok && location.hostname === 'www.xiaohongshu.com' && location.origin === 'https://www.xiaohongshu.com';
  ok = ok && location.pathname === '/explore';
  ok = ok && document.URL === 'https://www.xiaohongshu.com/explore';
  ok = ok && document.domain === 'xiaohongshu.com' && document.visibilityState === 'visible';
  var div = document.createElement('div');
  ok = ok && Object.prototype.toString.call(div) === '[object HTMLDivElement]';
  ok = ok && Object.getPrototypeOf(div) === div.constructor.prototype;
  ok = ok && typeof window.HTMLDocument !== 'undefined' ? false : true;
  ok = ok && Object.prototype.toString.call(document) === '[object HTMLDocument]';
  ok = ok && Object.prototype.toString.call(navigator) === '[object Navigator]';
  ok = ok && Function.prototype.toString.call(setTimeout).indexOf('[native code]') > -1;
  ok = ok && setTimeout.name === 'setTimeout';
  ok = ok && window.screen.width === 1920 && window.history.length === 1;
  ok = ok && typeof atob === 'function' && atob('aGVsbG8=') === 'hello';
  ok = ok && btoa('hello') === 'aGVsbG8=';
  ok = ok && typeof window.seccallback === 'function';
  window.seccallback(ok ? '{TOKEN}' : 'bad');
}})();
"
        );
        let code = program(&body);
        let vm = WebsectigaVm::new();
        let result = vm
            .run(
                &code,
                "Mozilla/5.0 Chrome/155.0.0.0",
                "Win32",
                "https://www.xiaohongshu.com/explore",
            )
            .expect("执行成功");
        assert_eq!(result, TOKEN, "宿主环境自查全部通过");
    }

    #[test]
    fn last_seccallback_call_wins() {
        let code = program(&format!(
            "window.seccallback('first'); window.seccallback('{TOKEN}');"
        ));
        let vm = WebsectigaVm::new();
        assert_eq!(
            vm.run(&code, "UA", "Win32", "https://www.xiaohongshu.com/explore")
                .expect("执行成功"),
            TOKEN
        );
    }

    #[test]
    fn rejects_short_or_invalid_code() {
        let vm = WebsectigaVm::new();
        assert_eq!(
            vm.run("too short", "UA", "Win32", "https://x/"),
            Err(VmError::CodeTooShort)
        );
        let no_marker = "x".repeat(1200);
        assert_eq!(
            vm.run(&no_marker, "UA", "Win32", "https://x/"),
            Err(VmError::InvalidCode)
        );
        // 标记前面不是 word 字符也不算
        let mut spaced = String::from(" () (window,{");
        spaced.push_str(&"x".repeat(1200));
        assert_eq!(
            vm.run(&spaced, "UA", "Win32", "https://x/"),
            Err(VmError::InvalidCode)
        );
    }

    #[test]
    fn invalid_output_is_reported() {
        let code = program("window.seccallback('not-hex');");
        let vm = WebsectigaVm::new();
        assert_eq!(
            vm.run(&code, "UA", "Win32", "https://x/"),
            Err(VmError::InvalidOutput("not-hex".to_owned()))
        );
    }

    #[test]
    fn uppercase_hex_is_preserved() {
        let upper = TOKEN.to_uppercase();
        let code = program(&format!("window.seccallback('{upper}');"));
        let vm = WebsectigaVm::new();
        assert_eq!(
            vm.run(&code, "UA", "Win32", "https://x/")
                .expect("执行成功"),
            upper,
            "PC 路径原样返回，不转小写"
        );
    }

    #[test]
    fn js_exception_is_reported() {
        let code = program("throw new Error('boom');");
        let vm = WebsectigaVm::new();
        let error = vm
            .run(&code, "UA", "Win32", "https://x/")
            .expect_err("抛错");
        match error {
            VmError::Runtime(message) => assert!(message.contains("boom"), "{message}"),
            other => panic!("应为 Runtime，实际 {other:?}"),
        }
    }

    #[test]
    fn timeout_interrupts_infinite_loop() {
        let code = program("while (true) {}");
        let vm = WebsectigaVm::new().with_timeout(Duration::from_millis(150));
        let started = Instant::now();
        let error = vm
            .run(&code, "UA", "Win32", "https://x/")
            .expect_err("超时");
        assert!(matches!(error, VmError::Timeout(_)), "实际 {error:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "应当及时中断");
    }

    #[test]
    fn missing_seccallback_is_invalid_output() {
        let code = program("var x = 1 + 1;");
        let vm = WebsectigaVm::new();
        assert_eq!(
            vm.run(&code, "UA", "Win32", "https://x/"),
            Err(VmError::InvalidOutput(String::new()))
        );
    }

    #[test]
    fn trait_object_maps_errors_to_login_error() {
        let vm: Box<dyn WebsectigaRuntime> = Box::new(WebsectigaVm::new());
        let code = program(&format!("window.seccallback('{TOKEN}');"));
        assert_eq!(
            vm.generate(&code, "UA", "https://www.xiaohongshu.com/explore")
                .expect("成功"),
            TOKEN
        );
        let err = vm.generate("short", "UA", "https://x/").expect_err("过短");
        assert!(
            err.to_string()
                .contains("scripting code is empty or truncated")
        );
    }
}

/// 默认 `_dsf` 程序超时（`sign.js` 的 `timeoutMs` 默认 10000）。
pub const DSF_TIMEOUT: Duration = Duration::from_secs(10);

/// `_dsf` 程序执行错误（Creator 的 DS 计划）。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DsfError {
    /// 程序文本为空，或既不含 `__$c` 也不含 `_dsf`。
    #[error("Creator DS program is missing or invalid")]
    InvalidProgram,
    /// 程序没有导出 `_dsf` 函数。
    #[error("Creator DS program did not export _dsf")]
    NotExported,
    /// 输出不是 16 个 0..255 整数。
    #[error("Creator _dsf output must be 16 bytes")]
    BadOutput,
    /// 执行超时。
    #[error("Creator DS program timed out after {0:?}")]
    Timeout(Duration),
    /// JS 异常或运行时错误。
    #[error("Creator DS program failed: {0}")]
    Runtime(String),
}

/// 在全新 QuickJS 上下文中运行服务端下发的 `_dsf` 程序（`sign.js` 的 `runDsfProgram`）。
///
/// 输入固定为 24 字节（`now` 的 8 字节小端 + `md5(api)` 的 16 字节）；沙箱里
/// 只暴露 `global`（`globalThis.global = globalThis`）；调用 `_dsf(null, input)`，
/// 返回 16 字节。
///
/// # Errors
/// 见 [`DsfError`]。
pub fn run_dsf_program(program: &str, input: [u8; 24]) -> Result<[u8; 16], DsfError> {
    run_dsf_program_with_timeout(program, input, DSF_TIMEOUT)
}

/// 可指定超时的 [`run_dsf_program`]（测试用）。
pub fn run_dsf_program_with_timeout(
    program: &str,
    input: [u8; 24],
    timeout: Duration,
) -> Result<[u8; 16], DsfError> {
    if program.is_empty() || !(program.contains("__$c") || program.contains("_dsf")) {
        return Err(DsfError::InvalidProgram);
    }
    let deadline = Instant::now() + timeout;
    let runtime = Runtime::new().map_err(|err| DsfError::Runtime(err.to_string()))?;
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime).map_err(|err| DsfError::Runtime(err.to_string()))?;

    let outcome: Result<[u8; 16], DsfError> = context.with(|ctx| {
        let eval = |source: String| -> Result<(), DsfError> {
            if let Err(err) = ctx.eval::<(), _>(source) {
                if Instant::now() >= deadline {
                    return Err(DsfError::Timeout(timeout));
                }
                let detail = describe_exception(&ctx);
                return Err(DsfError::Runtime(format!("{err}: {detail}")));
            }
            Ok(())
        };
        eval("globalThis.global = globalThis;".to_owned())?;
        eval(program.to_owned())?;
        let globals = ctx.globals();
        let dsf: rquickjs::Function = globals.get("_dsf").map_err(|_| DsfError::NotExported)?;
        let args =
            rquickjs::Array::new(ctx.clone()).map_err(|err| DsfError::Runtime(err.to_string()))?;
        for (index, byte) in input.iter().enumerate() {
            args.set(index, i32::from(*byte))
                .map_err(|err| DsfError::Runtime(err.to_string()))?;
        }
        let call = dsf.call::<_, rquickjs::Value>((rquickjs::Value::new_null(ctx.clone()), args));
        let result = match call {
            Ok(value) => value,
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(DsfError::Timeout(timeout));
                }
                let detail = describe_exception(&ctx);
                return Err(DsfError::Runtime(format!("{err}: {detail}")));
            }
        };
        // 兼容返回普通 Array 或 Uint8Array 等可迭代对象（新版 JSVMP 返回 Uint8Array）
        let array = if let Some(array) = result.clone().into_array() {
            array
        } else {
            let convert: rquickjs::Function = ctx
                .eval("(function(v){ return Array.from(v || []); })")
                .map_err(|err| DsfError::Runtime(err.to_string()))?;
            let converted = convert
                .call::<_, rquickjs::Value>((result,))
                .map_err(|err| DsfError::Runtime(err.to_string()))?;
            converted.into_array().ok_or(DsfError::BadOutput)?
        };
        if array.len() != 16 {
            return Err(DsfError::BadOutput);
        }
        let mut out = [0u8; 16];
        for (index, slot) in out.iter_mut().enumerate() {
            let item: rquickjs::Value = array
                .get(index)
                .map_err(|err| DsfError::Runtime(err.to_string()))?;
            let number = item.as_number().ok_or(DsfError::BadOutput)?;
            if number.fract() != 0.0 || !(0.0..=255.0).contains(&number) {
                return Err(DsfError::BadOutput);
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "已校验为 0..255 的整数"
            )]
            let byte = number as u8;
            *slot = byte;
        }
        Ok(out)
    });
    runtime.set_interrupt_handler(None);
    outcome
}

#[cfg(test)]
mod dsf_tests {
    use super::*;

    const PROGRAM: &str = r"
        function _dsf(unused, input) {
            var out = [];
            for (var i = 0; i < 16; i++) {
                out.push((input[i] ^ input[23 - i]) & 0xff);
            }
            return out;
        }
    ";

    #[test]
    fn runs_dsf_program_with_24_byte_input() {
        let mut input = [0u8; 24];
        for (index, slot) in input.iter_mut().enumerate() {
            *slot = u8::try_from(index + 1).expect("24");
        }
        let out = run_dsf_program(PROGRAM, input).expect("执行");
        let mut expected = [0u8; 16];
        for i in 0..16 {
            expected[i] = input[i] ^ input[23 - i];
        }
        assert_eq!(out, expected);
    }

    #[test]
    fn accepts_uint8array_dsf_output() {
        let program = r"
            function _dsf(unused, input) {
                var out = new Uint8Array(16);
                for (var i = 0; i < 16; i++) out[i] = i;
                return out;
            }
        ";
        let out = run_dsf_program(program, [0u8; 24]).expect("Uint8Array 输出");
        assert_eq!(out, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]);
    }

    #[test]
    fn rejects_invalid_dsf_program() {
        assert_eq!(
            run_dsf_program("", [0u8; 24]),
            Err(DsfError::InvalidProgram)
        );
        assert_eq!(
            run_dsf_program("var x = 1; // nothing here", [0u8; 24]),
            Err(DsfError::InvalidProgram)
        );
        assert_eq!(
            run_dsf_program("var __$c = 1; var other = 2;", [0u8; 24]),
            Err(DsfError::NotExported)
        );
        let bad = "function _dsf(){ return [1,2,3]; }";
        assert_eq!(run_dsf_program(bad, [0u8; 24]), Err(DsfError::BadOutput));
        let bad_range = "function _dsf(){ var a=[]; for(var i=0;i<16;i++)a.push(300); return a; }";
        assert_eq!(
            run_dsf_program(bad_range, [0u8; 24]),
            Err(DsfError::BadOutput)
        );
    }

    #[test]
    fn dsf_timeout_interrupts_loop() {
        let loop_program = "function _dsf(){ while(true){} } // _dsf";
        let started = Instant::now();
        let error =
            run_dsf_program_with_timeout(loop_program, [0u8; 24], Duration::from_millis(120))
                .expect_err("应超时");
        assert!(matches!(error, DsfError::Timeout(_)), "{error:?}");
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
