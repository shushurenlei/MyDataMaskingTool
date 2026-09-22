"""纯文本 .txt 处理器：自动探测编码读取、替换、按原编码写回。"""
from .base import Processor, SkipFile


class TxtProcessor(Processor):
    extensions = ('.txt',)

    def process(self, src, dst, engine):
        text, enc = self._read(src)
        new = engine.apply(text)
        with open(dst, 'w', encoding=enc) as f:
            f.write(new)
        return {'status': 'ok', 'hits': engine.hit_count(text), 'reason': ''}

    def _read(self, path):
        # 依次尝试常见中文编码
        for enc in ('utf-8', 'gbk', 'utf-16', 'big5', 'latin-1'):
            try:
                with open(path, encoding=enc) as f:
                    return f.read(), enc
            except UnicodeDecodeError:
                continue
        raise SkipFile('无法识别文本编码')
