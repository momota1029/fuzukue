approval-dock-pending = { $count } pending
approval-dock-pending-badge = { $count ->
    [one] { $count } pending approval
   *[other] { $count } pending approvals
}
approval-dock-review-count = { $count ->
    [one] { $count } request
   *[other] { $count } requests
}
approval-dock-conflicts = { $count } already resolved
