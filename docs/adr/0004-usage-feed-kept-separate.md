# Usage Feed kept separate from the core

The **Usage Feed** that other tools such as herdr read lives in its own crate. It depends on the core, and the core does not depend on it. The feed's format becomes a contract with outside tools, and keeping it separate stops core changes from silently changing it.
