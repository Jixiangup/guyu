// 代码块的复制按钮。Markdown 插件只生成 <button class="code-copy" data-copy>，
// 点击行为在这里统一挂一次，避免每个页面各写一份。
//
// 用 navigator.clipboard 为主，失败时回退到 textarea + execCommand：
// 后者虽然已废弃，但在非 HTTPS 的内网部署里仍是唯一能用的路径。

const FEEDBACK_MS = 1600;

async function writeClipboard(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // 落到下面的回退路径
  }

  try {
    const scratch = document.createElement('textarea');
    scratch.value = text;
    scratch.setAttribute('readonly', '');
    scratch.style.position = 'fixed';
    scratch.style.top = '-9999px';
    document.body.append(scratch);
    scratch.select();
    const copied = document.execCommand('copy');
    scratch.remove();
    return copied;
  } catch {
    return false;
  }
}

/** 取代码块里的纯文本。用 textContent 而不是 innerText：
 *  后者会按渲染结果插入换行，且对 display:none 的内容返回空。 */
function codeOf(button: HTMLElement): string | undefined {
  const block = button.closest('.code-block');
  const code = block?.querySelector('pre code');
  return code?.textContent ?? undefined;
}

function flash(button: HTMLElement, label: string) {
  const original = button.dataset.copyLabel ?? button.textContent ?? '复制';
  button.dataset.copyLabel = original;
  button.textContent = label;

  const timer = Number(button.dataset.copyTimer ?? 0);
  if (timer) window.clearTimeout(timer);

  button.dataset.copyTimer = String(
    window.setTimeout(() => {
      button.textContent = original;
      delete button.dataset.copied;
      delete button.dataset.copyFailed;
      delete button.dataset.copyTimer;
    }, FEEDBACK_MS),
  );
}

for (const button of document.querySelectorAll<HTMLElement>('[data-copy]')) {
  button.addEventListener('click', async () => {
    const source = codeOf(button);
    if (source === undefined) return;

    const copied = await writeClipboard(source.replace(/\n$/, ''));
    if (copied) {
      button.dataset.copied = '';
      delete button.dataset.copyFailed;
      flash(button, '已复制');
    } else {
      button.dataset.copyFailed = '';
      delete button.dataset.copied;
      flash(button, '复制失败');
    }
  });
}
