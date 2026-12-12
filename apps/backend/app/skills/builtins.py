from __future__ import annotations

from typing import Callable

from apps.backend.app.coding.plugin import builtin as coding_agent
from apps.backend.app.skills.plugins import BuiltinSkill, SkillHost

# Shipped with Iris. A new built-in adds its descriptor factory here.
_FACTORIES: tuple[Callable[[SkillHost], BuiltinSkill], ...] = (coding_agent,)


def builtin_skills(host: SkillHost) -> tuple[BuiltinSkill, ...]:
    return tuple(factory(host) for factory in _FACTORIES)
