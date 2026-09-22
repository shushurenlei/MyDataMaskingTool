"""Word .docx 处理器：遍历正文段落、表格、页眉页脚，段落级聚合替换。

取舍：为保证脱敏成功，段落级聚合 runs 文本后替换并写回首个 run、清空其余 run，
牺牲 run 级局部格式（局部加粗/字号），保留段落级格式。内审脱敏优先保证替换。
"""
import docx

from .base import Processor, ProcessError, SkipFile


class DocxProcessor(Processor):
    extensions = ('.docx',)

    def process(self, src, dst, engine):
        try:
            doc = docx.Document(src)
        except Exception as e:
            raise ProcessError(f'无法解析 docx: {e}')
        hits = 0
        hits += self._do_paragraphs(doc.paragraphs, engine)
        for table in doc.tables:
            for row in table.rows:
                for cell in row.cells:
                    hits += self._do_paragraphs(cell.paragraphs, engine)
        for section in doc.sections:
            for hf in (section.header, section.footer,
                       section.first_page_header, section.first_page_footer,
                       section.even_page_header, section.even_page_footer):
                try:
                    hits += self._do_paragraphs(hf.paragraphs, engine)
                    for t in hf.tables:
                        for row in t.rows:
                            for cell in row.cells:
                                hits += self._do_paragraphs(cell.paragraphs, engine)
                except Exception:
                    pass
        doc.save(dst)
        return {'status': 'ok', 'hits': hits, 'reason': ''}

    def _do_paragraphs(self, paragraphs, engine):
        n = 0
        for p in paragraphs:
            n += self._replace_para(p, engine)
        return n

    def _replace_para(self, p, engine):
        runs = p.runs
        if not runs:
            return 0
        text = ''.join(r.text for r in runs)
        if not text:
            return 0
        new = engine.apply(text)
        if new == text:
            return 0
        hits = engine.hit_count(text)
        # 写回首个 run，清空其余（保留段落级格式）
        runs[0].text = new
        for r in runs[1:]:
            r.text = ''
        return hits
