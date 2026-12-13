export function buildJpegCarouselPdf(
  slides: { bytes: Uint8Array; width: number; height: number }[],
): Buffer {
  const chunks: Buffer[] = [];
  const offsets: number[] = [0];
  let byteOffset = 0;

  const push = (chunk: Buffer): void => {
    chunks.push(chunk);
    byteOffset += chunk.byteLength;
  };
  const pushAscii = (value: string): void => {
    push(Buffer.from(value, "ascii"));
  };
  const addObject = (body: Buffer | string): number => {
    const id = offsets.length;
    offsets.push(byteOffset);
    pushAscii(`${String(id)} 0 obj\n`);
    if (typeof body === "string") {
      pushAscii(body);
    } else {
      push(body);
    }
    pushAscii("\nendobj\n");
    return id;
  };

  pushAscii("%PDF-1.4\n");
  const pageIds = slides.map((_, idx) => 3 + idx * 3);
  addObject("<< /Type /Catalog /Pages 2 0 R >>");
  addObject(
    `<< /Type /Pages /Kids [${pageIds.map((id) => `${String(id)} 0 R`).join(" ")}] /Count ${String(slides.length)} >>`,
  );

  for (let i = 0; i < slides.length; i += 1) {
    const slide = slides[i];
    if (slide === undefined) {
      continue;
    }
    const pageId = 3 + i * 3;
    const contentId = pageId + 1;
    const imageId = pageId + 2;
    const w = String(slide.width);
    const h = String(slide.height);
    const content = `q ${w} 0 0 ${h} 0 0 cm /Im0 Do Q`;
    addObject(
      `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${w} ${h}] /Resources << /XObject << /Im0 ${String(imageId)} 0 R >> >> /Contents ${String(contentId)} 0 R >>`,
    );
    addObject(
      `<< /Length ${String(Buffer.byteLength(content, "ascii"))} >>\nstream\n${content}\nendstream`,
    );
    const header = Buffer.from(
      `<< /Type /XObject /Subtype /Image /Width ${w} /Height ${h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${String(slide.bytes.byteLength)} >>\nstream\n`,
      "ascii",
    );
    const footer = Buffer.from("\nendstream", "ascii");
    addObject(Buffer.concat([header, slide.bytes, footer]));
  }

  const xrefOffset = byteOffset;
  pushAscii(`xref\n0 ${String(offsets.length)}\n0000000000 65535 f \n`);
  for (let i = 1; i < offsets.length; i += 1) {
    const offset = offsets[i] ?? 0;
    pushAscii(`${String(offset).padStart(10, "0")} 00000 n \n`);
  }
  pushAscii(
    `trailer\n<< /Size ${String(offsets.length)} /Root 1 0 R >>\nstartxref\n${String(xrefOffset)}\n%%EOF\n`,
  );
  return Buffer.concat(chunks);
}
