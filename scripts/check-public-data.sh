#!/usr/bin/env bash
# 提交前检查 staged diff，拦截常见的本机账号资料路径与会话凭证。
# 这不是完整 DLP：仍需人工检查个人数据、真实笔记链接/ID、截图和文案样本。
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
cd "$root"

files="$(git diff --cached --name-only --diff-filter=ACMR)"
if [[ -z "$files" ]]; then
  echo "No staged changes to inspect."
  exit 0
fi

blocked='(^|/)(operator-profile(\.local)?\.md|operator-profile\.template\.local\.md|voice-samples\.local|content-drafts\.local|analytics\.local|private-operator-data)(/|$)'
while IFS= read -r file; do
  if [[ "$file" =~ $blocked ]]; then
    echo "Blocked private operator data path: $file" >&2
    exit 1
  fi
done <<< "$files"

# 仅扫描新增/修改的 staged 行；不把仓库里既有的文档示例当作新泄露。
home_prefix='/User'
home_prefix+='s/'
patterns=(
  "$home_prefix[^/[:space:]]+/"
  'web_session=[^;[:space:]]{12,}'
  'xsec_token=[A-Za-z0-9_=%-]{24,}'
  'Cookie:[[:space:]]*[^[:space:]]*(a1|web_session)='
  'mobile/login\?qrId='
  'loginconfirm\?fullscreen='
)
for pattern in "${patterns[@]}"; do
  if git diff --cached --unified=0 --no-ext-diff | grep -E "$pattern"; then
    echo "Potential private data found in staged additions (pattern: $pattern). Review and redact before commit." >&2
    exit 1
  fi
done

echo "Staged diff passed basic privacy checks. Manually review account metrics, note IDs/links, screenshots, and writing samples before publishing."
