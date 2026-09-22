"""处理器基类与异常。"""


class ProcessError(Exception):
    """处理器通用异常"""


class SkipFile(ProcessError):
    """文件应跳过（加密/损坏/扫描件 PDF 等），不计为 bug"""


class Processor:
    """各格式处理器基类。

    子类需设置 extensions，并实现 process(src, dst, engine)。
    返回 dict: {'status': 'ok'|'skipped'|'failed', 'hits': int, 'reason': str}
    """
    extensions = ()

    def process(self, src, dst, engine):
        raise NotImplementedError
