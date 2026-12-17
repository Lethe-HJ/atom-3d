"""Emit the same 24,576-atom carbon-grid file used in the bond browser test."""
import sys
with open(sys.argv[1], "w", encoding="ascii", newline="\n") as out:
    out.write("24576\nspaced carbon chains\n")
    for k in range(24):
        for j in range(32):
            for i in range(32):
                out.write(f"C {i * 1.45:.2f} {j * 5} {k * 5}\n")
