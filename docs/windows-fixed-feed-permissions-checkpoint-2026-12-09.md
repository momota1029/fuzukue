# Windows fixed-feed permissions checkpoint — 2026-12-09

Captured on HNO3 at 2026-12-09 05:37 JST (2026-12-08 20:37 UTC), by read-only Windows PowerShell from WSL. This is a point-in-time ACL and membership inventory, not a write or replacement test. The live Windows `update-install\update-feed-source` selected `C:\Users\momot\AppData\Local\Fuzukue-SelfUpdate\update-feed`. The observed dogfood pointer was `channels\dogfood\manifest.json`; its length was 361 bytes and last-write time was 2026-12-08 06:15:30 UTC. No feed data or permissions were changed.

## ACLs

The pointer and its parent `channels\dogfood` are owned by `HNO3\momot`; inheritance is enabled on both. All of the following entries are inherited **allow** entries. There were no deny entries in the observed ACLs. The parent entries carry object- and container-inherit flags; pointer entries have no inheritance flags.

| Trustee | SID | Pointer | Parent directory |
|---|---|---|---|
| HNO3\CodexSandboxUsers | S-1-5-21-2944802950-2942779838-3765561409-1013 | Modify, Synchronize | Modify, Synchronize |
| Unresolved | S-1-5-21-693935498-2684161825-2066941102-4154689863 | Modify, Synchronize | Modify, Synchronize |
| NT AUTHORITY\SYSTEM | S-1-5-18 | FullControl | FullControl |
| BUILTIN\Administrators | S-1-5-32-544 | FullControl | FullControl |
| HNO3\momot | S-1-5-21-2944802950-2942779838-3765561409-1009 | FullControl | FullControl |

The pointer SDDL was `O:S-1-5-21-2944802950-2942779838-3765561409-1009G:S-1-5-21-2944802950-2942779838-3765561409-1009D:AI(A;ID;0x1301bf;;;S-1-5-21-2944802950-2942779838-3765561409-1013)(A;ID;0x1301bf;;;S-1-5-21-693935498-2684161825-2066941102-4154689863)(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;FA;;;S-1-5-21-2944802950-2942779838-3765561409-1009)`.

The parent SDDL was `O:S-1-5-21-2944802950-2942779838-3765561409-1009G:S-1-5-21-2944802950-2942779838-3765561409-1009D:AI(A;OICIID;0x1301bf;;;S-1-5-21-2944802950-2942779838-3765561409-1013)(A;OICIID;0x1301bf;;;S-1-5-21-693935498-2684161825-2066941102-4154689863)(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)(A;OICIID;FA;;;S-1-5-21-2944802950-2942779838-3765561409-1009)`.

The same five inherited entries were observed on `update-feed`, `channels`, and `Fuzukue-SelfUpdate`. At `C:\Users\momot\AppData\Local`, the sandbox group and unresolved SID have explicit inheritable Modify entries. SYSTEM, Administrators and momot entries there are inherited. The sandbox group also has an explicit inheritable Modify entry on `AppData`; determining the exact inherited-ACE origin for each descendant was not independently verified.

## Identities and access interpretation

The ACL grants the named trustees write and delete rights on the existing pointer and file creation and deletion rights in its parent. Thus tokens containing an enabled sandbox-group SID, SYSTEM, an enabled Administrators SID, momot's SID, or the unresolved SID can potentially write the pointer and create and replace it under these ACLs. This is an ACL-based assessment, not a Windows effective-access calculation for every possible token: deny-only groups, restricted tokens, mandatory integrity, privileges, other security mechanisms, and application-specific replacement semantics can change actual access. The unresolved SID could not be mapped to an account or group, so its membership and effective holders remain unknown.

- `CodexSandboxUsers` has two direct members, enabled local users `HNO3\CodexSandboxOffline` (SID ending 1014) and `HNO3\CodexSandboxOnline` (SID ending 1015). Membership alone does not establish what their actual sandbox tokens can do; no access check or impersonated test was performed.
- `BUILTIN\Administrators` has direct members `HNO3\Administrator` (SID ending 500) and `HNO3\momot` (SID ending 1009); both local accounts were reported enabled. Administrators membership is not necessarily enabled in a filtered token.
- The inspection process ran as `HNO3\momot`, SID ending 1009, at medium integrity. Its Administrators SID was deny-only; its direct momot FullControl ACE still grants rights subject to the above caveats. Enabled token groups included Everyone, BUILTIN\Users, INTERACTIVE, and Authenticated Users; none appeared as a trustee in the pointer or parent ACL.
- `BUILTIN\Users` direct members were `CodexSandboxOffline`, `CodexSandboxOnline`, Authenticated Users and INTERACTIVE. This membership does not add a Users ACE to the observed pointer or parent.

Evidence collected with `Get-Acl`, `icacls`, `Get-LocalGroupMember`, `Get-LocalUser`, `whoami /user`, `whoami /groups`, and `whoami /priv`. No exhaustive account-token enumeration, SID resolution outside the host, share-permission review, reparse-point analysis, or active write/create/replace probe was performed.
