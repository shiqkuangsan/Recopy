import {
  AppWindow,
  File,
  FileArchive,
  FileCode,
  FileImage,
  FileMusic,
  FilePlay,
  Files,
  FileText,
  Folder,
  type LucideIcon,
  type LucideProps,
} from "lucide-react";
import type { FileKind } from "../lib/types";

const ICONS: Record<FileKind, LucideIcon> = {
  image: FileImage,
  video: FilePlay,
  audio: FileMusic,
  pdf: FileText,
  document: FileText,
  archive: FileArchive,
  text: FileCode,
  folder: Folder,
  app: AppWindow,
  multiple: Files,
  other: File,
};

export function FileKindIcon({ kind, ...props }: { kind?: FileKind | "" } & LucideProps) {
  const Icon = (kind && ICONS[kind]) || File;
  return <Icon {...props} />;
}
