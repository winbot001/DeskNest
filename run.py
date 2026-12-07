from __future__ import annotations

import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parent
SRC = ROOT / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

if "--file-op" in sys.argv or "--fileop-service" in sys.argv:
    from desknest.fileop import main as fileop_main

    raise SystemExit(fileop_main(sys.argv))

from desknest.app import main


if __name__ == "__main__":
    raise SystemExit(main())
