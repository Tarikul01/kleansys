import { Trash2 } from "lucide-react";
import type { ReactNode } from "react";
import { Button, Check, Empty, Panel, Tag } from "../components/ui";
import type { DockerContainer, DockerImage, DockerOverview } from "../lib/api";
import { bytes, plural, sum } from "../lib/format";
import { useSelection } from "../lib/hooks";

/** What the user ticked. `images` holds every name of each ticked image. */
export type DockerPick = { containers: DockerContainer[]; images: DockerImage[]; imageCount: number; size: number };

const imageKey = (id: string) => `image ${id}`;
const distinct = <T,>(list: T[]) => [...new Set(list)];

/**
 * Every container with the image it runs from, grouped by Docker Compose project.
 * Docker keeps an image while any container uses it, so a ticked image always
 * has all of its containers ticked too.
 */
export function DockerApps({ id, title, detail, data, locked, onRemove }: {
  id: string;
  title: ReactNode;
  detail: ReactNode;
  data: DockerOverview;
  locked: boolean;
  onRemove: (pick: DockerPick) => void;
}) {
  const { selected, replace } = useSelection();
  const { containers, usedImages } = data;
  const usersOf = (image: string) => containers.filter((c) => c.imageId === image);
  const named = (image: string) => usedImages.filter((i) => i.id === image);

  const toggleContainers = (list: DockerContainer[], on: boolean) => {
    const next = new Set(selected);
    for (const c of list) on ? next.add(c.id) : next.delete(c.id);
    for (const image of distinct(list.map((c) => c.imageId))) {
      if (!on) next.delete(imageKey(image));
      else if (named(image).length > 0 && usersOf(image).every((c) => next.has(c.id))) next.add(imageKey(image));
    }
    replace([...next]);
  };
  const toggleImage = (image: string, on: boolean) => {
    const next = new Set(selected);
    if (on) for (const c of usersOf(image)) next.add(c.id);
    on ? next.add(imageKey(image)) : next.delete(imageKey(image));
    replace([...next]);
  };

  // Containers may have come or gone since they were ticked.
  const chosen = containers.filter((c) => selected.has(c.id));
  const imageTicked = (image: string) => selected.has(imageKey(image)) && usersOf(image).every((c) => selected.has(c.id));
  const imageIds = distinct(usedImages.map((i) => i.id)).filter(imageTicked);
  const pick: DockerPick = {
    containers: chosen,
    images: imageIds.flatMap(named),
    imageCount: imageIds.length,
    size: sum(chosen, (c) => c.size) + sum(imageIds, (id) => named(id)[0].size),
  };

  const projects = distinct(containers.map((c) => c.project)).sort((a, b) => (a === null ? 1 : b === null ? -1 : a.localeCompare(b)));

  return (
    <Panel
      id={id}
      title={title}
      detail={detail}
      actions={
        containers.length > 0 && (
          <Button tone={chosen.length > 0 ? "danger" : "plain"} disabled={locked || chosen.length === 0} onClick={() => onRemove(pick)}>
            <Trash2 size={15} />
            {chosen.length === 0 ? "Tick what to remove" : `Remove selected (up to ${bytes(pick.size)})`}
          </Button>
        )
      }
    >
      {containers.length === 0 ? (
        <Empty>No containers.</Empty>
      ) : (
        <div className="pb-3">
          <label className="flex items-center gap-3 px-4 py-1.5 text-xs text-muted">
            <Check
              label="Select all containers and images"
              checked={chosen.length === containers.length}
              partial={chosen.length > 0}
              disabled={locked}
              onChange={(on) => toggleContainers(containers, on)}
            />
            Select everything
          </label>
          {projects.map((project) => {
            const members = containers.filter((c) => c.project === project);
            const on = members.filter((c) => selected.has(c.id)).length;
            const images = distinct(members.map((c) => c.imageId)).filter((i) => named(i).length > 0);
            return (
              <div key={project ?? ""} className="mt-1.5 border-t border-line pt-1.5">
                <label className="flex items-center gap-3 px-4 py-1.5 hover:bg-raised/50">
                  <Check
                    label={`Select ${project ?? "containers outside a project"}`}
                    checked={on === members.length}
                    partial={on > 0}
                    disabled={locked}
                    onChange={(v) => toggleContainers(members, v)}
                  />
                  <span className="min-w-0 flex-1 font-medium break-all">{project ?? "Not part of a project"}</span>
                  <span className="text-xs whitespace-nowrap text-muted">
                    {plural(members.length, "container")}, {plural(images.length, "image")}
                  </span>
                </label>
                <ul>
                  {members.map((c) => {
                    const names = named(c.imageId);
                    const others = usersOf(c.imageId).filter((o) => o.id !== c.id);
                    return (
                      <li key={c.id}>
                        <label className="flex items-center gap-3 py-1.5 pr-4 pl-11 hover:bg-raised/50">
                          <Check label={`Select container ${c.name}`} checked={selected.has(c.id)} disabled={locked} onChange={(v) => toggleContainers([c], v)} />
                          <span className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1">
                            <span className="break-all">{c.name}</span>
                            <Tag tone={c.running ? "good" : "muted"}>{c.running ? "Running" : "Stopped"}</Tag>
                            <span className="text-xs text-muted">{c.status}</span>
                          </span>
                          <span className="whitespace-nowrap tabular-nums">{bytes(c.size)}</span>
                        </label>
                        {names.length > 0 && (
                          <label className="flex items-center gap-3 py-1.5 pr-4 pl-[4.5rem] text-muted hover:bg-raised/50">
                            <Check label={`Select image ${names[0].reference}`} checked={imageTicked(c.imageId)} disabled={locked} onChange={(v) => toggleImage(c.imageId, v)} />
                            <span className="min-w-0 flex-1">
                              <span className="break-all">Image {names.map(imageName).join(", ")}</span>
                              {others.length > 0 && <span className="block text-xs">Also used by {others.map((o) => o.name).join(", ")}</span>}
                            </span>
                            <span className="whitespace-nowrap tabular-nums">{bytes(names[0].size)}</span>
                          </label>
                        )}
                      </li>
                    );
                  })}
                </ul>
              </div>
            );
          })}
        </div>
      )}
    </Panel>
  );
}

export const shortId = (id: string) => id.replace("sha256:", "").slice(0, 12);
export const imageName = (i: DockerImage) => (i.reference === i.id ? shortId(i.id) : i.reference);
