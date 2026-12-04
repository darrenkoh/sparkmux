export const MAX_IMAGE_ATTACHMENTS = 8;
export const MAX_DIRECT_UPLOAD_BYTES = 18 * 1024 * 1024;
export const MAX_NORMALIZED_DIMENSION = 2048;

const DIRECT_IMAGE_TYPES = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);
const IMAGE_NAME_RE = /\.(png|jpe?g|webp|gif|heic|heif|bmp|avif|tiff?)$/i;

export type AttachedImageStatus = "uploading" | "ready" | "error";

export interface AttachedImageItem {
  id: string;
  name: string;
  previewUrl: string;
  status: AttachedImageStatus;
  path?: string;
  quotedPath?: string;
  bytes?: number;
  error?: string;
}

export function isSupportedImageFile(file: { type?: string; name?: string }): boolean {
  const mime = (file.type ?? "").trim().toLowerCase();
  if (mime) {
    return mime.startsWith("image/") && mime !== "image/svg+xml";
  }
  return IMAGE_NAME_RE.test(file.name ?? "");
}

export function needsClientNormalization(file: { type?: string; size: number }): boolean {
  const mime = (file.type ?? "").trim().toLowerCase();
  if (!DIRECT_IMAGE_TYPES.has(mime)) return true;
  return file.size > MAX_DIRECT_UPLOAD_BYTES;
}

export function scaledDimensions(
  width: number,
  height: number,
  maxDim = MAX_NORMALIZED_DIMENSION,
): { width: number; height: number } {
  if (width <= 0 || height <= 0 || maxDim <= 0) {
    return { width: Math.max(1, Math.round(width)), height: Math.max(1, Math.round(height)) };
  }
  const longest = Math.max(width, height);
  if (longest <= maxDim) {
    return { width: Math.round(width), height: Math.round(height) };
  }
  const scale = maxDim / longest;
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
  };
}

export function buildComposerMessage(draft: string, quotedPaths: readonly string[]): string {
  const paths = quotedPaths.map((p) => p.trim()).filter((p) => p.length > 0);
  const trimmedDraft = draft.trim();
  if (paths.length === 0) return trimmedDraft.length > 0 ? draft : "";
  if (trimmedDraft.length === 0) return paths.join(" ");
  return `${draft.trimEnd()} ${paths.join(" ")}`;
}

export function canSendComposer(
  draft: string,
  attachments: readonly Pick<AttachedImageItem, "status">[],
): boolean {
  if (attachments.some((item) => item.status === "uploading" || item.status === "error")) {
    return false;
  }
  const readyCount = attachments.filter((item) => item.status === "ready").length;
  return draft.trim().length > 0 || readyCount > 0;
}

export function extractClipboardImages(
  items:
    | Iterable<{ kind?: string; type?: string; getAsFile?: () => File | null }>
    | ArrayLike<{ kind?: string; type?: string; getAsFile?: () => File | null }>
    | null
    | undefined,
): File[] {
  if (!items) return [];
  const files: File[] = [];
  const list = Array.from(items as ArrayLike<{ kind?: string; type?: string; getAsFile?: () => File | null }>);
  for (const item of list) {
    if (item.kind !== "file") continue;
    const file = item.getAsFile?.();
    if (file && isSupportedImageFile({ type: file.type || item.type, name: file.name })) {
      files.push(file);
    }
  }
  return files;
}

export function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function loadImageElement(blob: Blob): Promise<{
  source: CanvasImageSource;
  width: number;
  height: number;
  cleanup: () => void;
}> {
  if (typeof createImageBitmap === "function") {
    return createImageBitmap(blob).then((bitmap) => ({
      source: bitmap,
      width: bitmap.width,
      height: bitmap.height,
      cleanup: () => bitmap.close(),
    }));
  }
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(blob);
    const img = new Image();
    img.onload = () => {
      resolve({
        source: img,
        width: img.naturalWidth || img.width,
        height: img.naturalHeight || img.height,
        cleanup: () => URL.revokeObjectURL(url),
      });
    };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error("Could not decode image."));
    };
    img.src = url;
  });
}

function canvasToBlob(canvas: HTMLCanvasElement, type: string, quality?: number): Promise<Blob | null> {
  return new Promise((resolve) => {
    canvas.toBlob((blob) => resolve(blob), type, quality);
  });
}

/**
 * Prepares an image file for upload. Standard PNG/JPEG/WebP/GIF files within the
 * size limit are uploaded untouched; HEIC/BMP/oversized images are decoded and
 * re-encoded via canvas so agent CLIs can read them reliably.
 */
export async function prepareImageForUpload(file: File): Promise<Blob> {
  if (!needsClientNormalization(file)) {
    return file;
  }
  if (typeof document === "undefined") {
    if (DIRECT_IMAGE_TYPES.has((file.type ?? "").toLowerCase()) && file.size <= MAX_DIRECT_UPLOAD_BYTES) {
      return file;
    }
    throw new Error("Unsupported image format. Please use PNG, JPEG, WebP, or GIF.");
  }

  let loaded: Awaited<ReturnType<typeof loadImageElement>>;
  try {
    loaded = await loadImageElement(file);
  } catch {
    throw new Error("Unsupported image format. Please use PNG, JPEG, WebP, or GIF.");
  }

  try {
    const { width, height } = scaledDimensions(loaded.width, loaded.height);
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      throw new Error("Could not prepare image for upload.");
    }
    ctx.drawImage(loaded.source, 0, 0, width, height);
    const targetMime = file.type === "image/png" && file.size <= MAX_DIRECT_UPLOAD_BYTES ? "image/png" : "image/jpeg";
    const blob = await canvasToBlob(canvas, targetMime, targetMime === "image/jpeg" ? 0.88 : undefined);
    if (!blob || blob.size === 0) {
      throw new Error("Could not encode image for upload.");
    }
    if (blob.size > MAX_DIRECT_UPLOAD_BYTES) {
      const smaller = await canvasToBlob(canvas, "image/jpeg", 0.72);
      if (!smaller || smaller.size > MAX_DIRECT_UPLOAD_BYTES) {
        throw new Error("Image is too large to upload (max 20 MB).");
      }
      return smaller;
    }
    return blob;
  } finally {
    loaded.cleanup();
  }
}
