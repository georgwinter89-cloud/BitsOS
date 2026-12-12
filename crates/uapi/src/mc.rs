//! MC's constants. Lane file. BitsOS's own numbers that the kernel and the programs share; no Linux table has them.

/// The program id of every process MCP's `run` started and of what descends from it (kept over fork and exec):
/// the kernel's `proc::MCP_PROGRAM`. The services read it from the label of a socket's peer (`proc::peer`,
/// `usys::label::mcp_run`) and refuse such a process what only Georg's own programs may do.
pub const MCP_PROGRAM: u32 = 1;

/// How long a message to a local service may take from its first byte to its end (RV-11): the kernel's local
/// tools door and the root services (`usys::paced::LINE_WAIT`) close a connection whose message is not whole
/// then, so a client that trickles a byte now and then holds no thread for ever. bitsmcp's `slow_ns` (a request
/// from its first byte, 408 after it) met the trickle first; this is its number.
pub const LINE_WAIT_NS: u64 = 10_000_000_000;

/// SOL_TCP option of BitsOS (W67 MR, "BS" 1): 1 before `listen` gives the listener the net stack's kept pool, so
/// it accepts 3 connections side by side when programs took every free page (bitsmcp sets it; CAP_NET_ADMIN
/// only). Far from Linux's SOL_TCP numbers (up to 46 in 7.3.1): Linux answers ENOPROTOOPT for it.
pub const TCP_BITSOS_RESERVE: u32 = 0x4253_0001;
