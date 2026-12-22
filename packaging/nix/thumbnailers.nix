{ lib, pkgs }:
let
  minimal = [
    pkgs.ffmpegthumbnailer
  ];

  # Everyday formats with 100% cache.nixos.org binary hits (no local compilation, no 3D/GIMP bloat):
  # videos, HEIF/HEIC, AVIF, JPEG XL, Office docs, EPUB/MOBI ebooks, fonts, and PDF/DjVu/comics.
  # Note: `libheif` and `libjxl` set `meta.outputsToInstall = [ "bin" ... ]`, whereas their
  # `share/thumbnailers/*.thumbnailer` files live in `.out`.
  recommended = minimal ++ [
    pkgs.libheif.out
    pkgs.libavif
    pkgs.libjxl.out
    pkgs.libgsf
    pkgs.gnome-epub-thumbnailer
    pkgs.gnome-font-viewer
    (if pkgs ? papers then pkgs.papers else pkgs.evince)
  ];

  # Adds Windows executable (.exe/.dll/.msi) icon thumbnails while keeping cache hits intact.
  full = recommended ++ [
    pkgs.icoextract
  ];

  presets = {
    none = [ ];
    inherit minimal recommended full;
  };

  # Expose only `/share/thumbnailers` (and optionally `bin/bwrap`) so thumbnailer providers
  # such as `papers` or `gnome-font-viewer` do not add unwanted GUI entries to the app launcher
  # or alter MIME associations. Because provider `/bin` directories are intentionally not linked
  # into `PATH`, rewrite any relative `TryExec=` or `Exec=` command in a `.thumbnailer` entry
  # to its absolute Nix store path and verify every target is executable at build time.
  mkBundle =
    { name ? "gds-thumbnailers"
    , description ? "Curated FreeDesktop thumbnailers for GDS Files"
    , packages
    , includeBubblewrap ? false
    , bubblewrap ? pkgs.bubblewrap
    }:
    let
      pkgPairs = map (pkg: {
        out = "${pkg}";
        bin = "${pkg.bin or pkg}";
      }) packages;
    in
    pkgs.runCommand name
      {
        meta = {
          inherit description;
          homepage = "https://github.com/GanDesktop/gds";
          license = lib.licenses.asl20;
          platforms = lib.platforms.linux;
        };
      }
      ''
        set -euo pipefail
        shopt -s nullglob

        mkdir -p "$out/share/thumbnailers"

        pkg_outs=(${lib.concatMapStringsSep " " (p: lib.escapeShellArg p.out) pkgPairs})
        pkg_bins=(${lib.concatMapStringsSep " " (p: lib.escapeShellArg p.bin) pkgPairs})

        resolve_exec() {
          local cmd="$1"
          local cur_out="$2"
          local cur_bin="$3"

          if [[ $cmd == /* ]]; then
            if [[ -f $cmd && -x $cmd ]]; then
              REPLY="$cmd"
              return 0
            fi
            echo "error: thumbnailer executable '$cmd' is missing or not executable" >&2
            return 1
          fi

          local dir cand
          for dir in \
            "$cur_bin/bin" "$cur_out/bin" "$cur_bin/libexec" "$cur_out/libexec"
          do
            cand="$dir/$cmd"
            if [[ -f $cand && -x $cand ]]; then
              REPLY="$cand"
              return 0
            fi
          done

          local j
          for ((j = 0; j < ''${#pkg_outs[@]}; j++)); do
            for dir in \
              "''${pkg_bins[$j]}/bin" "''${pkg_outs[$j]}/bin" \
              "''${pkg_bins[$j]}/libexec" "''${pkg_outs[$j]}/libexec"
            do
              cand="$dir/$cmd"
              if [[ -f $cand && -x $cand ]]; then
                REPLY="$cand"
                return 0
              fi
            done
          done

          echo "error: could not resolve relative thumbnailer executable '$cmd' in bundle packages" >&2
          return 1
        }

        process_thumbnailer() {
          local src="$1"
          local cur_out="$2"
          local cur_bin="$3"
          local base dest
          base="$(basename "$src")"
          dest="$out/share/thumbnailers/$base"

          if [[ -e $dest || -L $dest ]]; then
            echo "error: duplicate thumbnailer entry '$base' in bundle" >&2
            exit 1
          fi

          local in_section=0
          local changed=0
          local saw_exec=0
          local -a out_lines=()
          local line trimmed key val key_trimmed val_trimmed
          local exec_cmd exec_rest exec_quote inner

          while IFS= read -r line || [[ -n $line ]]; do
            trimmed="''${line#"''${line%%[![:space:]]*}"}"
            trimmed="''${trimmed%"''${trimmed##*[![:space:]]}"}"

            if [[ $trimmed == '['*']' ]]; then
              if [[ $trimmed == "[Thumbnailer Entry]" ]]; then
                in_section=1
              else
                in_section=0
              fi
              out_lines+=("$line")
              continue
            fi

            if [[ $in_section -eq 1 && -n $trimmed && $trimmed != '#'* && $line == *=* ]]; then
              key="''${line%%=*}"
              val="''${line#*=}"
              key_trimmed="''${key#"''${key%%[![:space:]]*}"}"
              key_trimmed="''${key_trimmed%"''${key_trimmed##*[![:space:]]}"}"
              val_trimmed="''${val#"''${val%%[![:space:]]*}"}"
              val_trimmed="''${val_trimmed%"''${val_trimmed##*[![:space:]]}"}"

              if [[ $key_trimmed == "TryExec" && -n $val_trimmed ]]; then
                resolve_exec "$val_trimmed" "$cur_out" "$cur_bin"
                if [[ $REPLY != "$val_trimmed" ]]; then
                  changed=1
                  line="TryExec=$REPLY"
                fi
              elif [[ $key_trimmed == "Exec" && -n $val_trimmed ]]; then
                saw_exec=1
                exec_quote=""
                if [[ $val_trimmed == \"* ]]; then
                  inner="''${val_trimmed#\"}"
                  if [[ $inner == *\"* ]]; then
                    exec_cmd="''${inner%%\"*}"
                    exec_rest="''${inner#*\"}"
                    exec_quote='"'
                  else
                    echo "error: malformed quoted Exec line in $src" >&2
                    exit 1
                  fi
                elif [[ $val_trimmed == \'* ]]; then
                  inner="''${val_trimmed#\'}"
                  if [[ $inner == *\'* ]]; then
                    exec_cmd="''${inner%%\'*}"
                    exec_rest="''${inner#*\'}"
                    exec_quote="'"
                  else
                    echo "error: malformed quoted Exec line in $src" >&2
                    exit 1
                  fi
                elif [[ $val_trimmed =~ ^([^[:space:]]+)([[:space:]].*)$ ]]; then
                  exec_cmd="''${BASH_REMATCH[1]}"
                  exec_rest="''${BASH_REMATCH[2]}"
                else
                  exec_cmd="$val_trimmed"
                  exec_rest=""
                fi

                resolve_exec "$exec_cmd" "$cur_out" "$cur_bin"
                if [[ $REPLY != "$exec_cmd" ]]; then
                  changed=1
                  line="Exec=''${exec_quote}''${REPLY}''${exec_quote}''${exec_rest}"
                fi
              fi
            fi

            out_lines+=("$line")
          done < "$src"

          if [[ $saw_exec -ne 1 ]]; then
            echo "error: thumbnailer entry '$src' is missing an Exec= key" >&2
            exit 1
          fi

          if [[ $changed -eq 0 ]]; then
            ln -s "$src" "$dest"
          else
            printf '%s\n' "''${out_lines[@]}" > "$dest"
          fi
        }

        for ((i = 0; i < ''${#pkg_outs[@]}; i++)); do
          tdir="''${pkg_outs[$i]}/share/thumbnailers"
          if [[ -d $tdir ]]; then
            for src in "$tdir"/*.thumbnailer; do
              process_thumbnailer "$src" "''${pkg_outs[$i]}" "''${pkg_bins[$i]}"
            done
          fi
        done

        ${lib.optionalString (includeBubblewrap && bubblewrap != null) ''
          mkdir -p "$out/bin"
          ln -s "${bubblewrap}/bin/bwrap" "$out/bin/bwrap"
        ''}
      '';

  resolveModulePackages = cfg:
    let
      presetList = presets.${cfg.preset};
      base =
        if cfg.packages != null then
          cfg.packages
        else if presetList == [ ] then
          [ ]
        else
          [
            (mkBundle {
              name = "gds-files-thumbnailers-${cfg.preset}";
              packages = presetList;
            })
          ];
    in
    lib.optional (cfg.bubblewrap != null) cfg.bubblewrap
    ++ base
    ++ cfg.extraPackages;
in
{
  inherit presets mkBundle resolveModulePackages;

  gds-thumbnailers = mkBundle {
    name = "gds-thumbnailers";
    description = "Recommended FreeDesktop thumbnailers and Bubblewrap sandbox for GDS Files";
    packages = recommended;
    includeBubblewrap = true;
  };

  gds-thumbnailers-full = mkBundle {
    name = "gds-thumbnailers-full";
    description = "Full FreeDesktop thumbnailers bundle and Bubblewrap sandbox for GDS Files";
    packages = full;
    includeBubblewrap = true;
  };
}
