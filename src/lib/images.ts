// Pictures for the AI chat: checked in the window, shrunk when they are huge, and turned into base64.

const TYPES = ['image/png', 'image/jpeg', 'image/webp', 'image/gif'];
/** Longest side sent to the assistant; bigger pictures are only slower and dearer, not clearer. */
const MAX_SIDE = 1600;
const SHRINK_ABOVE = 3 * 1024 * 1024;
export const MAX_IMAGE_BYTES = 8 * 1024 * 1024;
export const MAX_IMAGES = 6;

export interface PreparedImage { name: string; mime: string; data: string }

const readBase64 = (blob: Blob) =>
  new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).split(',')[1] ?? '');
    reader.onerror = () => reject(new Error('Gagal membaca gambar'));
    reader.readAsDataURL(blob);
  });

export const isImage = (file: Blob) => TYPES.includes(file.type);

export async function prepareImage(file: Blob, name: string): Promise<PreparedImage> {
  if (!isImage(file)) throw new Error(`${name} bukan PNG, JPG, WEBP atau GIF`);
  let blob: Blob = file;
  if (file.type !== 'image/gif') {
    const bitmap = await createImageBitmap(file);
    const side = Math.max(bitmap.width, bitmap.height);
    if (side > MAX_SIDE || file.size > SHRINK_ABOVE) {
      const scale = Math.min(1, MAX_SIDE / side);
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.round(bitmap.width * scale));
      canvas.height = Math.max(1, Math.round(bitmap.height * scale));
      const ctx = canvas.getContext('2d');
      if (ctx) {
        ctx.fillStyle = '#ffffff'; // JPEG has no transparency
        ctx.fillRect(0, 0, canvas.width, canvas.height);
        ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
        const shrunk = await new Promise<Blob | null>((done) => canvas.toBlob(done, 'image/jpeg', 0.88));
        if (shrunk && shrunk.size < file.size) blob = shrunk;
      }
    }
    bitmap.close();
  }
  if (blob.size > MAX_IMAGE_BYTES) throw new Error(`${name} terlalu besar (maksimal 8 MB)`);
  return { name, mime: blob.type, data: await readBase64(blob) };
}

export const MAX_FILES = 10;
export const MAX_FILE_BYTES = 50 * 1024 * 1024;

/** Any file as base64, untouched: the assistant opens it by path, whatever its type. */
export const prepareFile = async (file: File): Promise<{ name: string; data: string }> => {
  if (file.size === 0) throw new Error(`${file.name} kosong`);
  if (file.size > MAX_FILE_BYTES) throw new Error(`${file.name} terlalu besar (maksimal 50 MB)`);
  return { name: file.name, data: await readBase64(file) };
};

export const formatSize = (bytes: number) =>
  bytes >= 1024 * 1024 ? `${(bytes / 1024 / 1024).toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`;

/** A pasted web link is worth trying as a picture only when it looks like one. */
export const looksLikeImageLink = (text: string) =>
  /^https?:\/\/\S+$/i.test(text) &&
  (/\.(png|jpe?g|gif|webp)(\?|#|$)/i.test(text) || /(image|img|photo|picture|cdn|media|upload|thumb)/i.test(text));
