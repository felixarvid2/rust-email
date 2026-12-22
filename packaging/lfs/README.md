# Kuvert i AI-native LFS

`lfs.patch` lägger till Kuvert i [felixarvid2/LFS](https://github.com/felixarvid2/LFS):

- receptet `recipes/kuvert`, låst till en commit här, som `hylla`
- `kuvert` bland paketen i `tools/cosmic/install-all.sh`
- texterna i `README.md`, `docs/agent.md` och `docs/bygglista.md`, där Thunderbird
  blir reserven för andra konton

Kör i en klon av LFS, med sökvägen till den här katalogen:

```bash
git apply --index ../rust-email/packaging/lfs/lfs.patch
```

Bygg och installera sedan:

```bash
sudo lpkg install kuvert
```

`mailto:`-länkar öppnas i Kuvert när inget annat e-postprogram finns. Finns det
flera väljer du i COSMIC:s inställningar, under *Standardprogram*.

För att slippa skriva in klient-id på datorn kan de byggas in, se slutet av
[docs/inloggning.md](../../docs/inloggning.md).

Uppgradera genom att ändra `version` och `commit` i `recipes/kuvert/recipe.toml`.
