"""Villages grown from a seed on land that is already there.

`land` reads a height grid, `lanes` finds ways over it, `grow` chooses the site, lays the roads, the
square and the lanes in the order a village would, and divides their sides into plots; `chart` draws
the plan. Nothing here changes the land. x is east, y north, metres; arrays are [row: y, column: x].
"""
