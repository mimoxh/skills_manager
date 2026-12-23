import { useState } from "react";
import { Download, ExternalLink, FileText } from "lucide-react";
import releaseNotes from "../../../RELEASE_NOTES.md?raw";
import { fileSize } from "../../lib/text";
import { useShell } from "../../shell";
import { Button, Note, Tag } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { Markdown } from "../ui/Markdown";

/** macOS 只提供发布页跳转；其他平台在程序内下载，校验 SHA-256 后替换。 */
const IS_MAC = navigator.userAgent.includes("Macintosh");

export function AboutCard() {
  const { updates } = useShell();
  const [notes, setNotes] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const { appUpdate: info, appUpdateChecking: checking, appUpdateInstalling: installing, appUpdateInstalled: installed } = updates;
  const fresh = Boolean(info?.hasUpdate) && !installed;
  const canInstall = !IS_MAC && Boolean(info?.canAutoInstall);

  return (
    <>
      <div className="sm-row">
        <span className="sm-grow">
          <span className="sm-row"><b>{installed ? `v${installed.version} 已准备好` : fresh ? `发现 v${info!.latestVersion}` : `v${__APP_VERSION__}`}</b>{fresh && <Tag tone="amber">可更新</Tag>}</span>
          <span className="sm-t3 sm-block">
            {installed ? "重启后生效" : installing ? "正在下载并校验…" : checking ? "正在检查…" : fresh ? `现在是 v${__APP_VERSION__}` : info ? "已是最新版本" : "启动后会自动检查一次"}
          </span>
        </span>
        {installed
          ? <Button kind="main" onClick={() => void updates.restartApp()}>立即重启</Button>
          : fresh && canInstall
            ? <Button disabled={installing} icon={Download} kind="main" onClick={() => setConfirming(true)}>{installing ? "下载中…" : "下载并安装"}</Button>
            : <Button disabled={checking || installing} onClick={() => void updates.checkAppUpdate(false)}>{checking ? "检查中…" : "检查更新"}</Button>}
      </div>
      {installed && <Note>{installed.message}</Note>}
      {fresh && info?.message && !IS_MAC && <Note>{info.message}</Note>}
      {fresh && IS_MAC && <Note>请从发布页下载新版本并手动替换。</Note>}
      {fresh && info?.releaseNotes && <details><summary>v{info.latestVersion} 的说明</summary><div className="sm-notes"><Markdown text={info.releaseNotes} /></div></details>}
      <div className="sm-wrap">
        <Button aria-expanded={notes} icon={FileText} onClick={() => setNotes((shown) => !shown)} small>{notes ? "收起版本说明" : `v${__APP_VERSION__} 版本说明`}</Button>
        <Button icon={ExternalLink} onClick={() => void updates.openReleasePage()} small>打开发布页</Button>
      </div>
      {notes && <div aria-label="版本说明" className="sm-notes" role="region"><Markdown text={releaseNotes} /></div>}
      {confirming && (
        <Dialog
          footer={
            <>
              <Button onClick={() => setConfirming(false)}>取消</Button>
              <Button
                data-autofocus=""
                kind="main"
                onClick={() => {
                  setConfirming(false);
                  void updates.installAppUpdate();
                }}
              >
                下载并安装
              </Button>
            </>
          }
          icon={Download}
          onClose={() => setConfirming(false)}
          title={`安装 v${info?.latestVersion ?? ""}？`}
        >
          <p>下载{info?.assetSize ? `约 ${fileSize(info.assetSize)}` : "新版本"}，SHA-256 校验通过后替换当前程序；校验不通过不会安装。完成后需要重启。</p>
        </Dialog>
      )}
    </>
  );
}
