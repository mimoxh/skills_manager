import { useEffect, useState } from "react";
import { FileCode, FileText, ShieldAlert } from "lucide-react";
import { api } from "../../api";
import { errorText, shortRevision } from "../../lib/text";
import { fileSize } from "../../lib/text";
import type { LibraryRevisionEntry, LibraryRevisionFiles, LibrarySkillEntry, RevisionFileText } from "../../types";
import { Icon, Note, Select, Tag } from "../ui/kit";
import { Markdown, splitFrontmatter } from "../ui/Markdown";
import { generalVariant } from "./model";
import { Verification } from "./Verification";

/** 选一个版本，看它在各工具的验证结果和里面的文件。默认是推荐版本。 */
export function VerifyTab({ skill, onChanged }: { skill: LibrarySkillEntry; onChanged: () => Promise<void> }) {
  const options = skill.variants.flatMap((variant) =>
    variant.versions.flatMap((version) =>
      version.revisions.map((revision) => ({
        revision,
        value: revision.revision,
        label: `${variant.name} · v${version.version}${version.revisions.length > 1 ? `（${shortRevision(revision.revision)}）` : ""}${variant.recommended?.revision === revision.revision ? " · 推荐" : ""}`,
      }))));
  const [picked, setPicked] = useState<string | null>(null);
  const fallback = generalVariant(skill)?.recommended?.revision;
  const current = options.find((option) => option.value === picked) ?? options.find((option) => option.value === fallback) ?? options[0];
  if (!current) return <p className="sm-t3 sm-gap-top">这个 Skill 还没有版本。</p>;
  const { revision } = current;
  return (
    <>
      {options.length > 1 && (
        <div className="sm-row sm-gap-top">
          <Select hideLabel label="查看哪个版本" onChange={setPicked} options={options} value={current.value} />
        </div>
      )}
      <Verification
        key={revision.revision}
        onChanged={onChanged}
        records={revision.verifications ?? []}
        verify={(target, manual, note) => api.verifyLibraryRevision(revision.revision, target, manual, note)}
      />
      <Files key={`files/${revision.revision}`} revision={revision} />
    </>
  );
}

const isCode = (path: string) => !/\.(md|markdown|txt)$/i.test(path);

function Files({ revision }: { revision: LibraryRevisionEntry }) {
  const [listing, setListing] = useState<LibraryRevisionFiles | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [content, setContent] = useState<RevisionFileText | null>(null);
  const [error, setError] = useState<string | null>(null);
  const files = [...(listing?.files ?? [])].sort((a, b) => Number(b.path === "SKILL.md") - Number(a.path === "SKILL.md") || a.path.localeCompare(b.path));
  const path = picked ?? files[0]?.path ?? null;

  useEffect(() => {
    let current = true;
    api.getLibraryRevisionFiles(revision.revision)
      .then((next) => current && setListing(next))
      .catch((cause) => current && setError(errorText(cause)));
    return () => {
      current = false;
    };
  }, [revision.revision]);

  useEffect(() => {
    if (!path) return;
    let current = true;
    setContent(null);
    setError(null);
    api.readLibraryRevisionFile(revision.revision, path)
      .then((next) => current && setContent(next))
      .catch((cause) => current && setError(errorText(cause)));
    return () => {
      current = false;
    };
  }, [path, revision.revision]);

  return (
    <>
      <div className="sm-sect sm-sect-tight">
        <h2>文件</h2>
        {listing && <span className="sm-t3">{files.length} 个{listing.writeProtected ? " · 只读" : ""}</span>}
        {listing && !listing.writeProtected && revision.integrity !== "missing" && (
          <Tag icon={ShieldAlert} title="有文件或目录没能设为只读（例如所在磁盘不支持权限，或文件另有硬链接）。请不要直接修改，要改请新建草稿。" tone="amber">未完全只读</Tag>
        )}
      </div>
      <div className="sm-files">
        <nav aria-label="文件">
          {files.map((file) => (
            <button aria-pressed={file.path === path} key={file.path} onClick={() => setPicked(file.path)} title={`${file.path} · ${fileSize(file.size)}`} type="button">
              <Icon icon={isCode(file.path) ? FileCode : FileText} size={15} />
              <span className="sm-cut">{file.path}</span>
            </button>
          ))}
        </nav>
        <div className="sm-doc">
          {error && <Note tone="red">{error}</Note>}
          {!content && !error && <p className="sm-t3">{path || !listing ? "读取中…" : "没有文件"}</p>}
          {content?.truncated && <p className="sm-t3">文件较大，只显示前 256 KiB。</p>}
          {content && <FileBody path={content.path} text={content.text} />}
        </div>
      </div>
    </>
  );
}

function FileBody({ path, text }: { path: string; text: string }) {
  if (!/\.(md|markdown)$/i.test(path)) return <pre>{text}</pre>;
  const { meta, body } = splitFrontmatter(text);
  return (
    <>
      {meta && <pre className="sm-meta">{meta}</pre>}
      <Markdown text={body} />
    </>
  );
}
