"use client";

import * as React from "react";

import { CaretDownIcon } from "@phosphor-icons/react";
import * as AccordionPrimitive from "@radix-ui/react-accordion";

import { cn } from "@/lib/utils";

const Accordion = AccordionPrimitive.Root;

const AccordionItem = React.forwardRef<
  React.ElementRef<typeof AccordionPrimitive.Item>,
  React.ComponentPropsWithoutRef<typeof AccordionPrimitive.Item>
>(({ className, ...props }, ref) => <AccordionPrimitive.Item ref={ref} className={cn("border-b", className)} {...props} />);
AccordionItem.displayName = "AccordionItem";

const AccordionTrigger = React.forwardRef<
  React.ElementRef<typeof AccordionPrimitive.Trigger>,
  React.ComponentPropsWithoutRef<typeof AccordionPrimitive.Trigger>
>(({ className, children, ...props }, ref) => (
  <AccordionPrimitive.Header className="flex">
    <AccordionPrimitive.Trigger
      ref={ref}
      className={cn(
        "group text-foreground hover:text-primary focus-visible:ring-ring focus-visible:ring-offset-background flex flex-1 items-center justify-between gap-5 py-[18px] text-left text-[1.02rem] font-semibold tracking-[-0.015em] transition-colors focus-visible:ring-2 focus-visible:ring-offset-4 focus-visible:outline-none [&[data-state=open]_.faq-chevron]:rotate-180",
        className,
      )}
      {...props}
    >
      <span>{children}</span>
      <CaretDownIcon
        aria-hidden="true"
        weight="bold"
        size={14}
        className="faq-chevron text-muted-foreground group-hover:text-foreground shrink-0 transition-[transform,color] duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]"
      />
    </AccordionPrimitive.Trigger>
  </AccordionPrimitive.Header>
));
AccordionTrigger.displayName = AccordionPrimitive.Trigger.displayName;

const AccordionContent = React.forwardRef<
  React.ElementRef<typeof AccordionPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof AccordionPrimitive.Content>
>(({ className, children, ...props }, ref) => (
  <AccordionPrimitive.Content
    ref={ref}
    className="data-[state=closed]:animate-accordion-up data-[state=open]:animate-accordion-down overflow-hidden"
    {...props}
  >
    <div className={cn("text-muted-foreground max-w-[62ch] pt-0 pr-10 pb-[18px] text-[0.9375rem] leading-[1.72]", className)}>
      {children}
    </div>
  </AccordionPrimitive.Content>
));
AccordionContent.displayName = AccordionPrimitive.Content.displayName;

export { Accordion, AccordionItem, AccordionTrigger, AccordionContent };
